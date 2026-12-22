"""Exercise paired reconnect with two synthetic desktops and real loopback TURN/TCP."""
import argparse
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import ssl
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
IP = "127.0.0.1"


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise RuntimeError(f"Check fixture compatibility with this checkout ({old})")
    return text.replace(old, new)


def build(repo, temp, target, fail_once):
    # All harness sources and the transient Cargo lock are outside the repository.
    crates = json.dumps(str(repo / "crates") + "/", ensure_ascii=False)[:-1]
    manifest = (HERE / "Cargo.toml.in").read_text().replace('"iris/crates/', crates)
    (temp / "Cargo.toml").write_text(manifest)
    shutil.copy(repo / "Cargo.lock", temp / "Cargo.lock")
    src = temp / "src"
    src.mkdir()
    app = repo / "app/src"
    main = (app / "main.rs").read_text()
    main = main[main.index("mod calls;"):main.index("fn main() {")]
    for name in ("clipboard", "native", "origin", "vault"):
        main = replace_once(main, f"mod {name};", "")
    head = """#![allow(unused_imports,dead_code)]
extern crate self as tauri;
extern crate self as iris_input;
mod mock;
use mock::{AppHandle, Manager, State, Input, clipboard, native, vault};
"""
    main = replace_once(main, "use tauri::{Manager, State};", "")
    main = head + main.replace("#[tauri::command]", "") + (HERE / "scenario.rs").read_text()
    (src / "main.rs").write_text(main)
    shutil.copy(HERE / "mock.rs", src)
    for file in ("session.rs", "calls.rs", "devices.rs"):
        body = (app / file).read_text().replace("#[tauri::command]", "")
        if file != "devices.rs":
            body = replace_once(body, "crate::vault::local_key(", "crate::vault::local_key(&app, ")
        if file == "session.rs" and fail_once:
            # Inject one failure in the temporary session copy only. The last
            # case lets a now-obsolete invitation race the next round's Dial.
            if fail_once == "host-after-offer":
                anchor = "call.publish(self.transport.take_private_invite(), self.transport.ready());"
                before = """
                let offer = self.transport.take_private_invite();
                let inject = offer.is_some() && call.recovering();
                call.publish(offer, self.transport.ready());
                """
                after = ""
            else:
                anchor = "pending.extend(self.transport.poll()?);"
                role = "self.options.host()" if fail_once == "host" else "!self.options.host()"
                before = f"let inject = {role} && self.call.as_ref().is_some_and(|c| c.recovering());"
                after = anchor
            body = replace_once(body, anchor, before + """
            static FAILED: AtomicBool = AtomicBool::new(false);
            if inject && !FAILED.swap(true, Ordering::AcqRel) {
                std::fs::write("failed-once", b"").unwrap();
                self.network_lost = true;
                return Err(LOST.into());
            }
            """ + after)
        (src / file).write_text(body)

    # Apple native-tls doesn't consult SSL_CERT_FILE. Trust only the fixture's
    # additional CA in the generated directory client, with hostname checks on.
    directory = repo / "crates/directory"
    copy = temp / "directory"
    (copy / "src").mkdir(parents=True)
    manifest = (directory / "Cargo.toml").read_text()
    manifest = manifest.replace('path = "../', 'path = ' + crates)
    (copy / "Cargo.toml").write_text(manifest + '\nnative-tls = "0.2"\n')
    client = (directory / "src/lib.rs").read_text()
    client = replace_once(client, "connect_async_with_config,", "connect_async_tls_with_config,")
    client = replace_once(client, "let (mut socket, _) = connect_async_with_config(url, Some(config), true)", """
        let ca = std::fs::read(std::env::var("SSL_CERT_FILE").unwrap()).unwrap();
        let tls = native_tls::TlsConnector::builder()
            .add_root_certificate(native_tls::Certificate::from_pem(&ca).unwrap())
            .build().unwrap();
        let connector = tokio_tungstenite::Connector::NativeTls(tls);
        let (mut socket, _) = connect_async_tls_with_config(url, Some(config), true, Some(connector))""")
    (copy / "src/lib.rs").write_text(client)
    cargo = ["cargo", "build", "--offline", "-j", "2", "--target-dir", str(target)]
    env = dict(os.environ, CARGO_PROFILE_DEV_DEBUG="0")
    subprocess.run(cargo, check=True, cwd=temp, env=env)
    subprocess.run(cargo + ["--locked", "--manifest-path", str(repo / "server/Cargo.toml")],
                   check=True, cwd=temp, env=env)


async def copy_stream(reader, writer):
    while chunk := await reader.read(65536):
        writer.write(chunk)
        await writer.drain()


async def bridge(reader, writer, port, *, streams=None, header=b"", tls=None):
    upstream = None
    try:
        other, upstream = await asyncio.open_connection(IP, port, ssl=tls)
        if header:
            upstream.write(header)
            await upstream.drain()
        if streams is not None:
            streams.add((writer, upstream))
        pipes = [asyncio.create_task(copy_stream(reader, upstream)),
                 asyncio.create_task(copy_stream(other, writer))]
        try:
            await asyncio.wait(pipes, return_when=asyncio.FIRST_COMPLETED)
        finally:
            for pipe in pipes:
                pipe.cancel()
            await asyncio.gather(*pipes, return_exceptions=True)
    except (OSError, asyncio.IncompleteReadError):
        pass
    finally:
        if streams is not None:
            streams.discard((writer, upstream))
        writer.close()
        if upstream:
            upstream.close()


def local_port(server):
    return server.sockets[0].getsockname()[1]


async def run_client(binary, repo, temp, ca, wss, streams):
    env = dict(os.environ, IRIS_WSS_URL=f"wss://{IP}:{local_port(wss)}",
               SSL_CERT_FILE=str(ca), RUST_BACKTRACE="0", HOME=str(temp), TMPDIR=str(temp))
    variable = "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
    env[variable] = str(repo / "native/out")
    child = await asyncio.create_subprocess_exec(str(binary), cwd=temp, env=env)
    try:
        async def exercise():
            marker = temp / "cut-turn"
            while child.returncode is None and not marker.exists():
                await asyncio.sleep(.01)
            if child.returncode is not None or not streams:
                raise RuntimeError("First stream did not establish any TURN connections")
            print(f"Closing {len(streams)} existing TURN/TCP connections", flush=True)
            for front, back in list(streams):
                front.transport.abort()
                back.transport.abort()
            if await child.wait() != 0:
                raise RuntimeError("Session assertions failed")
        await asyncio.wait_for(exercise(), timeout=150)
    finally:
        if child.returncode is None:
            child.kill()
            await child.wait()


async def run(repo, temp, target, fixture, ice):
    # Only the relay address advertised by this isolated CrossDesk is changed.
    streams = set()
    original = json.loads(ice["CROSSDESK_ICE_SERVERS"])[0]["urls"][0]
    turn_port = int(re.fullmatch(r"turn:127\.0\.0\.1:(\d+)\?transport=tcp", original)[1])

    async def turn(reader, writer):
        await bridge(reader, writer, turn_port, streams=streams)

    gate = await asyncio.start_server(turn, IP, 0)
    async with gate:
        address = f"turn:{IP}:{local_port(gate)}?transport=tcp"
        ice["CROSSDESK_ICE_SERVERS"] = json.dumps([{"urls": [address]}])
        ca = fixture.certificates(temp, False, False)
        signal_env = dict(ice, HOME=str(temp), TMPDIR=str(temp), PATH="/usr/bin:/bin",
                          CROSSDESK_MAX_CONNECTIONS="128", CROSSDESK_AUTH_WORKERS="2",
                          CROSSDESK_AUTH_TIMEOUT_SECONDS="60")
        with (temp / "startup.log").open("w") as log:
            signal = subprocess.Popen([fixture.ROOT / "loopback-server", "0", str(temp)],
                                      cwd=temp, env=signal_env, stdin=subprocess.DEVNULL,
                                      stdout=log, stderr=subprocess.STDOUT)
            try:
                port = fixture.wait_for_tls(signal, temp, False)
                broker = await asyncio.create_subprocess_exec(
                    str(target / "debug/iris-presence"), cwd=temp,
                    env={"IRIS_BIND": f"{IP}:0"}, stdout=asyncio.subprocess.PIPE)
                try:
                    line = await asyncio.wait_for(broker.stdout.readline(), 10)
                    presence = int(re.search(rb"127\.0\.0\.1:(\d+)", line)[1])
                    incoming = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                    incoming.load_cert_chain(temp / "api.crossdesk.cn_bundle.crt",
                                             temp / "api.crossdesk.cn.key")
                    outgoing = ssl.create_default_context(cafile=str(ca))

                    async def route(reader, writer):
                        try:
                            request = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 5)
                        except (OSError, asyncio.IncompleteReadError, asyncio.TimeoutError):
                            writer.close()
                            return
                        directory = request.startswith(b"GET /iris/presence ")
                        await bridge(reader, writer, presence if directory else port,
                                     header=request, tls=None if directory else outgoing)

                    async with await asyncio.start_server(route, IP, 0, ssl=incoming) as wss:
                        await run_client(target / "debug/iris-turn-check", repo, temp, ca, wss, streams)
                finally:
                    if broker.returncode is None:
                        broker.terminate()
                    await broker.wait()
            finally:
                fixture.terminate(signal)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path.cwd(), help="IrisDesk checkout")
    parser.add_argument("--target-dir", type=Path, help="optional, reusable Cargo build directory")
    parser.add_argument("--fail-once", choices=["host", "viewer", "host-after-offer"],
                        help="also simulate one unilateral failure during recovery")
    options = parser.parse_args()
    repo = options.repo.resolve()
    if sys.platform not in {"darwin", "linux"}:
        parser.error("Use a macOS or Linux host")
    for path in ("app/src/main.rs", "scripts/wss/run.py", "native/out",
                 ".native/fixtures/loopback-turn", ".native/fixtures/loopback-server"):
        if not (repo / path).exists():
            parser.error(f"Missing {path}. See README.md")
    os.umask(0o077)
    spec = importlib.util.spec_from_file_location("fixture", repo / "scripts/wss/run.py")
    fixture = importlib.util.module_from_spec(spec)
    sys.dont_write_bytecode = True
    spec.loader.exec_module(fixture)
    with tempfile.TemporaryDirectory(prefix="iris-turn-") as work:
        temp = Path(work).resolve()
        target = (options.target_dir or temp / "target").resolve()
        build(repo, temp, target, options.fail_once)
        with fixture.relay(argparse.Namespace(turn=True, check=False)) as ice:
            asyncio.run(run(repo, temp, target, fixture, ice))
        if options.fail_once and not (temp / "failed-once").exists():
            raise RuntimeError("Single-sided recovery fault was not exercised")
    print("PASS paired TURN interruption and recovery")


if __name__ == "__main__":
    main()
