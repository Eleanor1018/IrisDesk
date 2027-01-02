"""Exercise paired reconnect with two synthetic desktops and real loopback TURN/TCP."""
import argparse
import asyncio
from contextlib import asynccontextmanager, nullcontext
import importlib.util
import ipaddress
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


def build(repo, temp, target, fail_once, force_both, *, live=False, mobile=False, local_desk_origin=None,
          require_tiles=False):
    # All harness sources and the transient Cargo lock are outside the repository.
    crates = json.dumps(str(repo / "crates") + "/", ensure_ascii=False)[:-1]
    manifest = (HERE / "Cargo.toml.in").read_text().replace('"iris/crates/', crates)
    if live:
        for name in ("directory", "session"):
            manifest = replace_once(manifest, f'path = "{name}"', 'path = ' + crates + name + '"')
    if mobile:
        # The mobile ABI and desktop must share the fixture-only directory CA.
        library = repo / "mobile/core"
        copy = temp / "mobile"
        shutil.copytree(library / "src", copy / "src")
        deps = (library / "Cargo.toml").read_text()
        for name in ("directory", "session"):
            deps = replace_once(deps, f'"../../crates/{name}"', f'"../{name}"')
        (copy / "Cargo.toml").write_text(deps.replace('"../../crates/', crates))
        manifest += '\niris-mobile = {path = "mobile"}\nserde_json = "1"\n'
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
use mock::{AppHandle, Manager, State, Input, clipboard, desktop, native, vault};
"""
    main = replace_once(main, "use tauri::{Manager, State};", "")
    main = head + main.replace("#[tauri::command]", "") + (HERE / "scenario.rs").read_text()
    if mobile:
        shutil.copy(HERE / "mobile.rs", src)
        shutil.copy(HERE / "mobile_restart.rs", src)
        main = replace_once(
            main, "mod first_share;", "mod first_share;\nmod mobile;")
        main = replace_once(main, "fn main() -> Result<(), String> {",
                            "fn desktop() -> Result<(), String> {")
        main += "\nfn main() -> Result<(), String> { mobile::run() }\n"
    if require_tiles:
        # A second high-contrast H.264 frame alone cannot prove repair.
        main = replace_once(main, "reported && detail::refined()",
                            "reported && detail::refined() && detail::REPAIRED.load(SeqCst)")
    (src / "main.rs").write_text(main)
    shutil.copy(HERE / "mock.rs", src)
    shutil.copy(HERE / "first_share.rs", src)
    shutil.copy(HERE / "desk_live.rs", src)
    shutil.copy(HERE / "detail.rs", src)
    shutil.copy(HERE / "latency.rs", src)
    for name in ("clipboard_worker.rs", "refresh.rs", "service.rs", "shortcuts.rs", "tools.rs", "transfer.rs"):
        shutil.copy(app / name, src)
    wake = (app / "wake.rs").read_text().replace("#[tauri::command]", "")
    # Even a regression in relay authorization cannot send a LAN broadcast.
    wake = replace_once(wake.split("#[cfg(test)]")[0], "MagicPacket::new(&mac)", "crate::mock::capture_wake(mac)")
    (src / "wake.rs").write_text(wake)
    for file in ("session.rs", "calls.rs", "devices.rs", "desk.rs"):
        body = (app / file).read_text().replace("#[tauri::command]", "")
        if require_tiles and file == "session.rs":
            # Observe the real idle presentation path only in the generated
            # harness. No changes to packet flow, codec, or timing thresholds.
            # Session::present shadows "next" after detail_viewer.present:
            # first snapshot the decoder input, then inspect the view output.
            anchor = "let next = self.transport.peer.take();"
            body = replace_once(body, anchor, anchor + " let idle = next.is_none();")
            body = replace_once(body, "view.tick(next)?;", """
                let repaired = idle && next.is_some();
                view.tick(next)?;
                if repaired {
                    crate::detail::REPAIRED.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            """)
        if force_both and file == "calls.rs":
            # Match the viewer's forced policy on the fixture's host as well.
            body = replace_once(body, "relay: false,", "relay: true,")
        if file != "devices.rs":
            body = replace_once(body, "crate::vault::local_key(", "crate::vault::local_key(&app, ")
        if file == "session.rs" and fail_once and fail_once != "allocation":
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
                anchor = "pending.extend(messages);"
                role = "self.options.host()" if fail_once.endswith("host") else "!self.options.host()"
                when = ("self.transport.checking_ice() && self.step == Step::Connecting"
                        if fail_once.startswith("initial-") else "self.call.as_ref().is_some_and(|c| c.recovering())")
                before = f"let inject = {role} && {when};"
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

    cargo = ["cargo", "build", "--offline", "-j", "2", "--target-dir", str(target)]
    env = dict(os.environ, CARGO_PROFILE_DEV_DEBUG="0")
    if live:
        # Use the unmodified directory client and the platform trust store.
        subprocess.run(cargo, check=True, cwd=temp, env=env)
        return

    # The loopback build cannot inherit a live deployment from the shell.
    env.pop("IRISDESK_DESK_ORIGIN", None)
    if local_desk_origin:
        if not re.fullmatch(r"wss://127\.0\.0\.1:[0-9]+", local_desk_origin):
            raise ValueError("Expected a loopback desk origin")
        env["IRISDESK_DESK_ORIGIN"] = local_desk_origin

    # Both the app and shared call state must use the same fixture directory
    # client. Keep every other library linked to its real checkout.
    shared = repo / "crates/session"
    copy = temp / "session"
    shutil.copytree(shared / "src", copy / "src")
    manifest = (shared / "Cargo.toml").read_text()
    manifest = manifest.replace('path = "../', 'path = ' + crates)
    manifest = replace_once(manifest, 'path = ' + crates + 'directory"', 'path = "../directory"')
    (copy / "Cargo.toml").write_text(manifest)
    if fail_once == "allocation":
        # Observe the real retry without injecting an error into Rust.
        source = copy / "src/call.rs"
        anchor = "self.recovery.advance(Instant::now())?;"
        source.write_text(replace_once(source.read_text(), anchor, anchor + """
            if self.recovery.round == 1 {
                std::fs::write("failed-once", b"").unwrap();
            }
        """))

    # Apple native-tls doesn't consult SSL_CERT_FILE. Trust only the fixture's
    # additional CA in the generated directory client, with hostname checks on.
    directory = repo / "crates/directory"
    copy = temp / "directory"
    shutil.copytree(directory / "src", copy / "src")
    manifest = (directory / "Cargo.toml").read_text()
    (copy / "Cargo.toml").write_text(manifest.replace('path = "../', 'path = ' + crates))

    # Both presence and device login now use this socket factory. Leave
    # address racing, DNS names and certificate verification intact.
    socket = copy / "src/socket.rs"
    socket.write_text(replace_once(socket.read_text(), "native_tls::TlsConnector::new()", """{
                let ca = std::fs::read(std::env::var("SSL_CERT_FILE").unwrap()).unwrap();
                native_tls::TlsConnector::builder()
                    .add_root_certificate(native_tls::Certificate::from_pem(&ca).unwrap())
                    .build()
            }"""))
    subprocess.run(cargo, check=True, cwd=temp, env=env)
    subprocess.run(cargo + ["--locked", "--manifest-path", str(repo / "server/Cargo.toml")],
                   check=True, cwd=temp, env=env)


class Network:
    """Only the fixture's existing sockets are cut. The system route never changes."""
    def __init__(self, handover, replacement, slow_turn, stop, fail_allocation,
                 first_share=False, text_size=None, software_host=False, scroll=False, ipv6_wss=False,
                 interaction_latency=False, text_delay_ms=0):
        self.wss_host = "::1" if ipv6_wss else IP
        self.interaction_latency = interaction_latency
        self.text_size = text_size
        self.scroll = scroll
        self.software_host = software_host
        self.profile_path = f"/fixture-{os.urandom(12).hex()}" if first_share else ""
        self.fail_allocation = fail_allocation
        self.rejected = 0
        self.handover = handover
        self.slow_turn = slow_turn
        self.turn_delay = 0.290 if slow_turn else text_delay_ms / 1000
        self.stop = stop
        self.replacement = replacement
        self.source = IP
        self.reopened = set()
        self.connections = {"TURN": set(), "signal": set(), "presence": set()}
        self.offline = False
        self.retired = set()
        self.discarded = 0

    def discard(self, writer):
        if writer not in self.retired:
            return False
        self.discarded += 1
        return True

    def blocked(self, kind):
        return self.offline and (self.handover != "directory" or kind == "presence")

    async def interrupt(self):
        groups = self.connections if self.handover else {"TURN": self.connections["TURN"]}
        if self.handover == "directory":
            groups = {"presence": self.connections["presence"]}
        if not all(groups.values()):
            raise RuntimeError("Expected open connections on every affected path")
        self.offline = bool(self.handover)
        for name, streams in groups.items():
            print(f"Interrupting {len(streams)} {name} connections", flush=True)
            for front, back in list(streams):
                if self.handover in ("stall", "jitter"):
                    # Simulate an old NAT binding that silently drops traffic.
                    self.retired.update([front, back])
                else:
                    front.transport.abort()
                    back.transport.abort()
        if self.handover == "jitter":
            await asyncio.sleep(1.2)
            self.retired.clear()
            self.offline = False
            if not self.discarded:
                raise RuntimeError("No traffic discarded during jitter")
            print("Original route available again", flush=True)
        elif self.offline:
            await asyncio.sleep(4)
            self.source = self.replacement or IP
            self.offline = False
            print("Replacement route available", flush=True)


async def copy_stream(reader, writer, network):
    while chunk := await reader.read(65536):
        if network.discard(writer):
            continue
        writer.write(chunk)
        await writer.drain()


async def delayed_stream(reader, writer, network):
    # Delay each packet independently. Sleeping in copy_stream would also
    # throttle throughput and distort the traffic that triggers ICE checks.
    queue = asyncio.Queue(maxsize=64)
    loop = asyncio.get_running_loop()

    async def collect():
        while True:
            try:
                chunk = await reader.read(65536)
            except OSError:
                chunk = b""
            await queue.put((loop.time() + network.turn_delay, chunk))
            if not chunk:
                return

    task = asyncio.create_task(collect())
    try:
        while True:
            due, chunk = await queue.get()
            if not chunk:
                return
            await asyncio.sleep(max(0, due - loop.time()))
            if not network.discard(writer):
                writer.write(chunk)
                await writer.drain()
    finally:
        task.cancel()
        await asyncio.gather(task, return_exceptions=True)


async def bridge(reader, writer, port, network, kind, *, header=b"", tls=None):
    upstream = None
    streams = network.connections[kind]
    try:
        if network.blocked(kind):
            return
        source = network.source
        other, upstream = await asyncio.open_connection(
            IP, port, ssl=tls, local_addr=(source, 0))
        if network.blocked(kind) or network.source != source:
            return
        if network.replacement and upstream.get_extra_info("sockname")[0] == network.replacement:
            network.reopened.add(kind)
        if header:
            upstream.write(header)
            await upstream.drain()
        streams.add((writer, upstream))
        downstream = delayed_stream if kind == "TURN" and network.turn_delay else copy_stream
        pipes = [asyncio.create_task(copy_stream(reader, upstream, network)),
                 asyncio.create_task(downstream(other, writer, network))]
        try:
            await asyncio.wait(pipes, return_when=asyncio.FIRST_COMPLETED)
        finally:
            for pipe in pipes:
                pipe.cancel()
            await asyncio.gather(*pipes, return_exceptions=True)
    except (OSError, asyncio.IncompleteReadError):
        pass
    finally:
        streams.discard((writer, upstream))
        writer.close()
        if upstream:
            upstream.close()


def local_port(server):
    return server.sockets[0].getsockname()[1]


class SessionFailure(RuntimeError):
    """A client failed its scenario. Setup errors must still stop the suite."""


async def run_client(binary, repo, temp, ca, wss, network):
    host = f"[{network.wss_host}]" if ":" in network.wss_host else network.wss_host
    env = dict(os.environ, IRIS_WSS_URL=f"wss://{host}:{local_port(wss)}",
               SSL_CERT_FILE=str(ca), RUST_BACKTRACE="0", HOME=str(temp), TMPDIR=str(temp))
    variable = "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
    env[variable] = str(repo / "native/out")
    env["IRIS_FIXTURE_STOP"] = network.stop or ""
    env["IRIS_FIXTURE_HANDOVER"] = network.handover or ""
    env["IRIS_FIXTURE_PROFILE_PATH"] = network.profile_path
    env["IRIS_FIXTURE_SOFTWARE_HOST"] = "1" if network.software_host else "0"
    env["IRIS_FIXTURE_TEXT_SIZE"] = network.text_size or ""
    env["IRIS_FIXTURE_SCROLL"] = "1" if network.scroll else "0"
    env["IRIS_FIXTURE_LATENCY"] = (
        ("slow" if network.slow_turn else "normal") if network.interaction_latency else "")
    child = await asyncio.create_subprocess_exec(str(binary), cwd=temp, env=env)
    try:
        async def exercise():
            if network.interaction_latency:
                if await child.wait() != 0:
                    raise SessionFailure("Interaction latency assertions failed")
                return
            marker = temp / "cut-turn"
            while child.returncode is None and not marker.exists():
                await asyncio.sleep(.01)
            if child.returncode is not None:
                raise SessionFailure("Session failed before network interruption")
            await network.interrupt()
            if await child.wait() != 0:
                raise SessionFailure("Session failed after network interruption")
            if network.replacement:
                if network.reopened != set(network.connections):
                    raise RuntimeError("Some services did not use the replacement source")
                print("PASS fresh source IP for TURN, signaling and presence")
        await asyncio.wait_for(exercise(), timeout=150)
    except asyncio.TimeoutError as exc:
        raise SessionFailure("Client exceeded the 150s scenario deadline") from exc
    finally:
        if child.returncode is None:
            child.kill()
            await child.wait()


@asynccontextmanager
async def proxy_turn(temp, ice, network):
    # Only the relay address advertised by this isolated CrossDesk is changed.
    original = json.loads(ice["CROSSDESK_ICE_SERVERS"])[0]["urls"][0]
    turn_port = int(re.fullmatch(r"turn:127\.0\.0\.1:(\d+)\?transport=tcp", original)[1])

    async def turn(reader, writer):
        if network.fail_allocation and not (temp / "failed-once").exists():
            network.rejected += 1
            writer.transport.abort()
            return
        await bridge(reader, writer, turn_port, network, "TURN")

    gate = await asyncio.start_server(turn, IP, 0)
    async with gate:
        address = f"turn:{IP}:{local_port(gate)}?transport=tcp"
        ice["CROSSDESK_ICE_SERVERS"] = json.dumps([{"urls": [address]}])
        yield


async def run(repo, temp, target, fixture, ice, network, *, ca=None, client=run_client,
              relay_proxy=True):
    async with proxy_turn(temp, ice, network) if relay_proxy else nullcontext():
        ca = ca or fixture.certificates(temp, False, False)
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
                        if network.profile_path:
                            # Both WebSocket services must use the private path.
                            # Simulate the reverse proxy stripping this prefix.
                            prefix = b"GET " + network.profile_path.encode()
                            if not request.startswith((prefix + b"/", prefix + b" ")):
                                writer.close()
                                return
                            suffix = request[len(prefix):]
                            request = b"GET /" + suffix.removeprefix(b"/")
                        directory = request.startswith(b"GET /iris/presence ")
                        await bridge(reader, writer, presence if directory else port, network,
                                     "presence" if directory else "signal",
                                     header=request, tls=None if directory else outgoing)

                    async with await asyncio.start_server(route, network.wss_host, 0, ssl=incoming) as wss:
                        await client(target / "debug/iris-turn-check", repo, temp, ca, wss, network)
                finally:
                    if broker.returncode is None:
                        broker.terminate()
                    await broker.wait()
            finally:
                fixture.terminate(signal)


def run_trial(repo, target, fixture, options):
    # The client reads the CA from SSL_CERT_FILE at runtime. Only the build
    # is shared: each trial gets new services, certificates and marker files.
    with tempfile.TemporaryDirectory(prefix="iris-turn-run-") as work:
        temp = Path(work).resolve()
        source = options.replacement_source
        allocation = options.fail_once == "allocation"
        network = Network(options.handover, str(source) if source else None,
                          options.slow_turn, options.stop_offline, allocation, options.first_share,
                          options.static_text or options.scroll_text, options.software_host,
                          scroll=bool(options.scroll_text), ipv6_wss=options.ipv6_wss,
                          interaction_latency=options.interaction_latency,
                          text_delay_ms=options.text_delay_ms)
        with fixture.relay(argparse.Namespace(turn=True, check=False)) as ice:
            asyncio.run(run(repo, temp, target, fixture, ice, network))
        if options.require_tiles:
            print("PASS presented lossless text tiles after native video settled", flush=True)
        if options.fail_once and not (temp / "failed-once").exists():
            raise RuntimeError("Requested fault did not exercise a retry")
        if allocation:
            if not network.rejected:
                raise RuntimeError("No initial TURN connections were rejected")
            print(f"PASS retried after {network.rejected} rejected TURN connections")


def run_trials(repo, target, fixture, options):
    if options.runs == 1:
        return run_trial(repo, target, fixture, options)
    failed = []
    for index in range(1, options.runs + 1):
        print(f"RUN {index}/{options.runs}", flush=True)
        try:
            run_trial(repo, target, fixture, options)
        except SessionFailure as exc:
            failed.append(index)
            print(f"FAIL run={index} {exc}", flush=True)
        else:
            print(f"PASS run={index}", flush=True)
    print(f"SUMMARY runs={options.runs} passed={options.runs - len(failed)} "
          f"failed={len(failed)} failed_runs={failed}", flush=True)
    if failed:
        raise SystemExit(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path.cwd(), help="IrisDesk checkout")
    parser.add_argument("--target-dir", type=Path, help="optional, reusable Cargo build directory")
    parser.add_argument("--runs", type=int, default=1,
                        help="serial independent loopback trials sharing one build (default 1)")
    parser.add_argument("--mobile", action="store_true",
                        help="pair and redial via the mobile ABI, then interrupt the relay")
    parser.add_argument("--first-share", action="store_true",
                        help="start from empty profiles, share by code, then call from the directory")
    parser.add_argument("--software-host", action="store_true",
                        help="disable hardware encoding on the static-text host only")
    parser.add_argument("--require-tiles", action="store_true",
                        help="also require a post-decode lossless tile presentation on the healthy relay")
    text = parser.add_mutually_exclusive_group()
    sizes = ["1920x1080", "2560x1600", "2940x1912"]
    text.add_argument("--static-text", nargs="?", const="1920x1080", choices=sizes,
                      help="restore a static desktop over TURN (default 1080p) before interrupting the relay")
    text.add_argument("--scroll-text", nargs="?", const="2940x1912", choices=sizes,
                      help="measure decoded scrolling and detail recovery after stopping (default 2940x1912)")
    parser.add_argument("--fail-once", choices=["host", "viewer", "host-after-offer",
                                                "initial-host", "initial-viewer", "allocation"],
                        help="simulate one failure during initial ICE or recovery")
    parser.add_argument("--ipv6-wss", action="store_true",
                        help="use IPv6 loopback for client WSS and presence; keep relay on IPv4")
    parser.add_argument("--handover", choices=["drop", "stall", "directory", "jitter"],
                        help="replace all routes, disconnect only presence, or briefly drop traffic")
    parser.add_argument("--replacement-source", type=ipaddress.IPv4Address,
                        help="a second local IPv4 source to bind on new loopback upstream sockets")
    parser.add_argument("--slow-turn", action="store_true",
                        help="force both peers through TURN with 290 ms per downstream leg")
    parser.add_argument("--text-delay-ms", type=int, default=0,
                        help="add fixed downstream TURN delay per leg for text tests (0-1000 ms)")
    parser.add_argument("--interaction-latency", action="store_true",
                        help="measure synthetic click to decoded pixels via TURN/TCP, optionally with --slow-turn")
    parser.add_argument("--stop-offline", choices=["host", "viewer"],
                        help="stop one side during --handover drop and verify no reactivation")
    options = parser.parse_args()
    if options.runs < 1:
        parser.error("--runs must be positive")
    text_size = options.static_text or options.scroll_text
    if not 0 <= options.text_delay_ms <= 1000 or (options.text_delay_ms and not text_size):
        parser.error("--text-delay-ms requires a text test and a delay between 0 and 1000 ms")
    if options.interaction_latency and any((options.mobile, options.first_share, text_size,
                                            options.fail_once, options.handover)):
        parser.error("--interaction-latency requires a dedicated desktop session without interruption")
    if options.require_tiles and not text_size:
        parser.error("--require-tiles requires --static-text or --scroll-text")
    if options.software_host and not options.static_text:
        parser.error("--software-host requires --static-text")
    if options.mobile:
        if any((options.first_share, options.fail_once, options.stop_offline, text_size,
                options.replacement_source, options.slow_turn)) or options.handover not in (None, "drop"):
            parser.error("--mobile runs its own drop handover")
        options.handover = "drop"
    if text_size and any((options.first_share, options.handover, options.fail_once, options.slow_turn)):
        parser.error("text tests support only --text-delay-ms for network impairment")
    if options.first_share and any((options.handover, options.fail_once, options.stop_offline,
                                    options.replacement_source)):
        parser.error("--first-share is independent of fault scenarios")
    if options.handover in ("directory", "jitter") and (options.fail_once or options.replacement_source):
        parser.error("continuity tests require the original route and no additional failure")
    if options.stop_offline and (options.handover != "drop" or options.fail_once
                                 or options.replacement_source):
        parser.error("--stop-offline requires --handover drop without another fault or source change")
    source = options.replacement_source
    if source and (not options.handover or source.is_unspecified or source.is_multicast
                   or str(source) == IP):
        parser.error("--replacement-source requires --handover and a different local address")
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
        allocation = options.fail_once == "allocation"
        force_both = options.slow_turn or allocation or text_size or options.mobile or options.interaction_latency
        build(repo, temp, target, options.fail_once, force_both, mobile=options.mobile,
              require_tiles=options.require_tiles)
        run_trials(repo, target, fixture, options)
    if options.interaction_latency:
        print("PASS paired TURN click to decoded pixels")
    elif options.first_share:
        print("PASS first share and confirmed directory redial")
    elif options.handover in ("directory", "jitter"):
        print("PASS paired TURN stream continuity")
    else:
        print("PASS paired TURN offline stop" if options.stop_offline
              else "PASS paired TURN interruption and recovery")


if __name__ == "__main__":
    main()
