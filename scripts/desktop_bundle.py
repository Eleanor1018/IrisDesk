"""Export a Windows/Linux build kit from HEAD using Python 3.11+ and Git.

Set IRISDESK_DESK_ORIGIN to the same public WSS origin as the macOS build,
then run python3 scripts/desktop_bundle.py. No native builds or network access.
"""
import argparse
import hashlib
import inspect
import ipaddress
import os
from pathlib import Path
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


def build_desktop(origin):
    """Self-contained entry point copied to build-desktop.py in the ZIP."""
    import os
    from pathlib import Path
    import shutil
    import subprocess
    import sys

    bundle = {"win32": "nsis", "linux": "deb"}.get(sys.platform)
    if not bundle:
        sys.exit("Use Windows or Linux. See README.md for macOS.")
    root = Path(__file__).resolve().parent
    os.chdir(root)
    windows = sys.platform == "win32"
    npm = shutil.which("npm.cmd" if windows else "npm")
    if not npm:
        sys.exit("Install Node.js 24 and npm first.")
    for tool in ("cargo", "git", "xmake", "cmake", "ninja", "node"):
        if not shutil.which(tool):
            sys.exit(f"Missing {tool}. See README.md for dependencies.")
    python = root / ".venv" / ("Scripts/python.exe" if windows else "bin/python")
    if not python.is_file():
        subprocess.run([sys.executable, "-m", "venv", ".venv"], check=True)
    os.environ["PATH"] = str(python.parent) + os.pathsep + os.environ["PATH"]
    subprocess.run([python, "-m", "pip", "install", "setuptools", "wheel", "meson"], check=True)
    subprocess.run([npm, "ci"], check=True)
    subprocess.run([npm, "ci", "--prefix", "web"], check=True)
    subprocess.run([npm, "run", "web"], check=True)
    subprocess.run([python, "scripts/native.py"], check=True)
    subprocess.run([npm, "run", "tauri", "--", "build", "--bundles", bundle], check=True,
                   env=dict(os.environ, IRISDESK_DESK_ORIGIN=origin))
    print("Output:", root / "target" / "release" / "bundle" / bundle)


def export(output):
    origin = os.environ.get(ORIGIN_ENV, "")
    if not valid_origin(origin):
        sys.exit(f"Set {ORIGIN_ENV} to a public wss://host[:port] without a path or credentials.")
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    manifest = subprocess.check_output(["git", "show", f"{commit}:app/Cargo.toml"], cwd=ROOT)
    version = tomllib.loads(manifest.decode())["package"]["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9.-]+)?", version):
        sys.exit("Invalid desktop version")
    name = f"IrisDesk-{version}"
    output.mkdir(parents=True, exist_ok=True)
    archive = output / f"{name}-Windows-Linux-source.zip"
    checksum = archive.with_suffix(".zip.sha256")
    if archive.exists() or checksum.exists():
        sys.exit("Bundle already exists. Use --output-dir to choose another directory.")
    entry = inspect.getsource(build_desktop)
    entry += f"\n\nif __name__ == '__main__':\n    build_desktop({origin!r})\n"
    instructions = f"""IrisDesk {version} Windows / Linux 本机构建
源代码版本 {commit}

解压到短路径，按 README.md 准备编译工具和系统库，建议使用 Python 3.12。
Windows 需要 Visual Studio C++ 构建工具、Windows SDK 和 WebView2。
Ubuntu 24.04 的系统依赖清单见 .github/workflows/desktop.yml。

在解压后的项目目录中执行对应命令。首次构建会联网下载依赖。
Windows PowerShell    py -3 build-desktop.py
Ubuntu                python3 build-desktop.py

安装包保存在 target/release/bundle 下的 nsis 或 deb 目录。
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
        with staged.open("rb") as source:
            digest = hashlib.file_digest(source, "sha256").hexdigest()
        with archive.open("xb") as target, staged.open("rb") as source:
            shutil.copyfileobj(source, target)
        with checksum.open("x", encoding="ascii", newline="\n") as target:
            target.write(f"{digest}  {archive.name}\n")
    print(archive)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=ROOT / "target/release/bundle")
    os.umask(0o077)
    export(parser.parse_args().output_dir)
