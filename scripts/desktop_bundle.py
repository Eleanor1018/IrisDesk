"""Build a verified desktop installer or export a personal build kit from HEAD.

The default export needs only Python 3.11+ and Git. --build expects the web
and native prerequisites to be built, as in the desktop CI workflow.
"""
import argparse
import hashlib
import ipaddress
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
ORIGIN_ENV = "IRISDESK_DESK_ORIGIN"


def valid_origin(value):
    # app/build.rs accepts only a canonical WSS origin. Match the entire input
    # before parsing so control characters and empty query markers cannot vanish.
    match = re.fullmatch(r"wss://(\[[0-9a-f:]+\]|[a-z0-9.-]+)(?::([1-9][0-9]{0,4}))?", value)
    if not match:
        return False
    host, port = match.groups()
    if port and (port == "443" or int(port) > 65535):
        return False
    # The desktop adds a default port and a private /d/<64 hex> route at login.
    if len(value) + (0 if port else 4) + 67 > 250:
        return False
    try:
        ip = ipaddress.ip_address(host.strip("[]"))
    except ValueError:
        labels = host.split(".")
        return (len(labels) > 1 and labels[-1][:1].isalpha()
                and labels[-1] not in ("local", "localhost", "internal")
                and all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", label)
                        for label in labels))
    canonical = f"[{ip}]" if ip.version == 6 else str(ip)
    return host == canonical and ip.is_global and not ip.is_multicast


PLATFORMS = {
    "darwin": ("macOS", "app", "dmg"),
    "win32": ("Windows", "nsis", "exe"),
    "linux": ("Linux", "deb", "deb"),
}


def profile(origin, required=False):
    if not origin and not required:
        return "self-hosted"
    if not valid_origin(origin):
        sys.exit(f"Set {ORIGIN_ENV} to a public wss://host[:port] without a path or credentials.")
    return "personal-" + hashlib.sha256(origin.encode("ascii")).hexdigest()[:12]


def checksum(archive):
    with archive.open("rb") as source:
        digest = hashlib.file_digest(source, "sha256").hexdigest()
    with Path(str(archive) + ".sha256").open("x", encoding="ascii", newline="\n") as target:
        target.write(f"{digest}  {archive.name}\n")


def verify_build(binary, version, env):
    # Running this command cannot enroll a device or open a profile.
    env = env.copy()
    key = {"darwin": "DYLD_LIBRARY_PATH", "linux": "LD_LIBRARY_PATH", "win32": "PATH"}[sys.platform]
    env[key] = str(ROOT / "native/out") + os.pathsep + env.get(key, "")
    subprocess.run([binary, "--verify-desktop-build", version], env=env, check=True, timeout=20)


def build_installer(origin, commit, output):
    system, bundle, ext = PLATFORMS[sys.platform]
    arch = platform.machine().lower().replace("amd64", "x86_64").replace("aarch64", "arm64")
    version = tomllib.loads((ROOT / "app/Cargo.toml").read_text())["package"]["version"]
    name = f"IrisDesk-{version}-{system}-{arch}-{profile(origin)}-{commit[:12]}.{ext}"
    output.mkdir(parents=True, exist_ok=True)
    dest = output / name
    if dest.exists() or Path(str(dest) + ".sha256").exists():
        sys.exit("Installer already exists. Choose a new output directory.")
    release = ROOT / "target/release"
    raw = release / "bundle" / bundle

    def outputs():
        return {p: p.stat().st_mtime_ns for p in raw.glob(f"*.{ext}")}

    previous = outputs()
    env = dict(os.environ, IRISDESK_DESK_ORIGIN=origin)
    npm = shutil.which("npm.cmd" if sys.platform == "win32" else "npm")
    if not npm:
        sys.exit("Install Node.js 24 and npm first.")
    subprocess.run([npm, "run", "tauri", "--", "build", "--bundles", bundle],
                   cwd=ROOT, env=env, check=True)
    if sys.platform == "darwin":
        verify_build(release / "bundle/macos/IrisDesk.app/Contents/MacOS/irisdesk", version, env)
        subprocess.run(["bash", "scripts/dmg.sh", dest], cwd=ROOT, check=True)
    else:
        verify_build(release / ("irisdesk.exe" if sys.platform == "win32" else "irisdesk"), version, env)
        fresh = [p for p, stamp in outputs().items() if previous.get(p) != stamp]
        if len(fresh) != 1:
            sys.exit("Expected one newly built installer.")
        shutil.copyfile(fresh[0], dest)
    checksum(dest)
    print(dest)


def build_desktop(origin, commit):
    """Run from the source kit without a Git checkout or an external profile."""
    profile(origin, required=True)
    os.chdir(ROOT)
    windows = sys.platform == "win32"
    npm = shutil.which("npm.cmd" if windows else "npm")
    if not npm:
        sys.exit("Install Node.js 24 and npm first.")
    for tool in ("cargo", "git", "xmake", "cmake", "ninja", "node"):
        if not shutil.which(tool):
            sys.exit(f"Missing {tool}. See README.md for dependencies.")
    python = ROOT / ".venv" / ("Scripts/python.exe" if windows else "bin/python")
    if not python.is_file():
        subprocess.run([sys.executable, "-m", "venv", ".venv"], check=True)
    os.environ["PATH"] = str(python.parent) + os.pathsep + os.environ["PATH"]
    subprocess.run([python, "-m", "pip", "install", "setuptools", "wheel", "meson"], check=True)
    subprocess.run([npm, "ci"], check=True)
    subprocess.run([npm, "ci", "--prefix", "web"], check=True)
    subprocess.run([npm, "run", "web"], check=True)
    subprocess.run([python, "scripts/native.py"], check=True)
    build_installer(origin, commit, ROOT / "target/desktop-dist")


def revision():
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()


def export(output):
    origin = os.environ.get(ORIGIN_ENV, "")
    flavor = profile(origin, required=True)
    commit = revision()
    manifest = subprocess.check_output(["git", "show", f"{commit}:app/Cargo.toml"], cwd=ROOT)
    version = tomllib.loads(manifest.decode())["package"]["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9.-]+)?", version):
        sys.exit("Invalid desktop version")
    name = f"IrisDesk-{version}"
    output.mkdir(parents=True, exist_ok=True)
    archive = output / f"{name}-{flavor}-{commit[:12]}-source.zip"
    if archive.exists() or archive.with_suffix(".zip.sha256").exists():
        sys.exit("Bundle already exists. Use --output-dir to choose another directory.")
    entry = ("from scripts.desktop_bundle import build_desktop\n\n"
             f"build_desktop({origin!r}, {commit!r})\n")
    instructions = f"""IrisDesk {version} macOS / Windows / Linux 个人版 {flavor}
源代码版本 {commit}

解压到短路径，按 README.md 准备编译工具和系统库，建议使用 Python 3.12。
Windows 需要 Visual Studio C++ 构建工具、Windows SDK 和 WebView2。
Ubuntu 24.04 的系统依赖清单见 .github/workflows/desktop.yml。

在解压后的项目目录中执行对应命令。首次构建会联网下载依赖。
macOS                 python3 build-desktop.py
Windows PowerShell    py -3 build-desktop.py
Ubuntu                python3 build-desktop.py

安装包和 SHA-256 校验文件保存在 target/desktop-dist。
核对各端文件名中的 personal 标记和提交号一致后再联测。
此源码包和生成的安装包包含预设的公网接入地址，请仅分发给预期的使用者。
"""
    with tempfile.TemporaryDirectory(dir=output) as work:
        staged = Path(work) / archive.name
        with staged.open("xb") as target:
            subprocess.run(["git", "archive", "--format=zip", f"--prefix={name}/", commit],
                           cwd=ROOT, stdout=target, check=True)
        with zipfile.ZipFile(staged, "a", compression=zipfile.ZIP_DEFLATED) as kit:
            kit.writestr(f"{name}/build-desktop.py", entry)
            kit.writestr(f"{name}/BUILD-{version}.txt", instructions)
        with archive.open("xb") as target, staged.open("rb") as source:
            shutil.copyfileobj(source, target)
        checksum(archive)
    print(archive)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--build", action="store_true", help="package the prepared checkout on this OS")
    mode.add_argument("--profile", action="store_true", help="check and print the build profile only")
    parser.add_argument("--output-dir", type=Path)
    args = parser.parse_args()
    origin = os.environ.get(ORIGIN_ENV, "")
    required = os.environ.get("IRISDESK_REQUIRE_GATEWAY", "false").lower()
    if required not in ("true", "false"):
        parser.error("IRISDESK_REQUIRE_GATEWAY must be true or false")
    flavor = profile(origin, required=required == "true")
    if args.profile:
        print(flavor)
    elif args.build:
        if subprocess.run(["git", "diff", "--quiet", "HEAD", "--"], cwd=ROOT).returncode:
            sys.exit("Commit tracked changes before labeling an installer with the current revision.")
        build_installer(origin, revision(), (args.output_dir or ROOT / "target/desktop-dist").resolve())
    else:
        os.umask(0o077)
        export(args.output_dir or ROOT / "target/release/bundle")
