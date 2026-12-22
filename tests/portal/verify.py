"""Check sd-bus message signatures and permission boundaries on a private bus."""
import os
import subprocess
import sys
import traceback

import dbus
import dbus.lowlevel as wire
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

PORTAL = "org.freedesktop.portal."
CAST, DESKTOP = PORTAL + "ScreenCast", PORTAL + "RemoteDesktop"
SESSION = "/org/freedesktop/portal/desktop/session/test/only"
REQUEST = "/org/freedesktop/portal/desktop/request/test/"
LOGIN = "org.freedesktop.login1"
U = dbus.UInt32


class Backend:
    def __init__(self, case):
        self.case = case
        self.locked = False
        self.closed = False
        self.events = []
        self.steps = []
        self.error = None

    def handle(self, bus, message):
        if not isinstance(message, wire.MethodCallMessage):
            return
        try:
            self.process(bus, message)
        except Exception:
            self.error = traceback.format_exc()
            bus.send_message(wire.ErrorMessage(message, "test.Error", "invalid call"))
        return wire.HANDLER_RESULT_HANDLED

    def process(self, bus, message):
        method = message.get_member()
        iface = message.get_interface()
        args = message.get_args_list()
        reply = wire.MethodReturnMessage(message)
        if method == "Get":
            values = {"Id": "local", "Type": "wayland", "Active": True,
                      "Remote": False, "LockedHint": self.locked,
                      "version": U(5), "AvailableCursorModes": U(2)}
            reply.append(values[args[1]], signature="v")
        elif method == "Close":
            assert message.get_path() == SESSION
            self.closed = True
            return
        elif method.startswith("Notify"):
            assert iface == DESKTOP and args[0] == SESSION and not args[1]
            assert not self.closed and not self.locked
            self.events.append((method[6:], str(message.get_signature()), *args[2:]))
            if self.case == "locked":
                self.locked = True
            if self.case == "revoked":
                signal = wire.SignalMessage(SESSION, PORTAL + "Session", "Closed")
                signal.append({}, signature="a{sv}")
                bus.send_message(signal)
        else:
            owner = CAST if self.case == "view" else DESKTOP
            assert iface == (CAST if method == "SelectSources" else owner)
            opts = args[-1]
            assert "persist_mode" not in opts and "restore_token" not in opts
            path = REQUEST + opts["handle_token"]
            result = {}
            if method == "CreateSession":
                result["session_handle"] = SESSION
            else:
                assert args[0] == SESSION
                if method == "SelectDevices":
                    assert opts["types"] == 3
                elif method == "SelectSources":
                    assert opts["types"] == 1 and not opts["multiple"]
                else:
                    assert method == "Start"
                    if owner == DESKTOP:
                        result["devices"] = U(1 if self.case == "partial" else 3)
                    properties = {"source_type": U(1), "position": (1920, 0)}
                    if self.case != "no-size":
                        properties["size"] = (1280, 800)
                    streams = [(17, properties)] * (2 if self.case == "two" else 1)
                    result["streams"] = dbus.Array(streams, signature="(ua{sv})")
            self.steps.append(method)
            reply.append(path, signature="o")
            bus.send_message(reply)
            signal = wire.SignalMessage(path, PORTAL + "Request", "Response")
            cancel = self.case == "cancel" and method == "Start"
            signal.append(int(cancel), result, signature="ua{sv}")
            bus.send_message(signal)
            return
        bus.send_message(reply)

    def verify(self):
        assert self.closed
        expected = ["CreateSession", "SelectSources", "Start"]
        if self.case != "view":
            expected.insert(1, "SelectDevices")
        assert self.steps == expected, self.steps
        events = []
        if self.case in ("control", "revoked", "locked"):
            events.append(("PointerMotionAbsolute", "oa{sv}udd", 17, 1279, 799))
        if self.case == "control":
            events.extend([
                ("KeyboardKeysym", "oa{sv}iu", 0x10096EA, 1),
                ("KeyboardKeysym", "oa{sv}iu", 0x10096EA, 0),
                ("PointerMotionAbsolute", "oa{sv}udd", 17, 1279, 799),
                ("PointerAxisDiscrete", "oa{sv}ui", 1, 1),
                ("PointerAxisDiscrete", "oa{sv}ui", 0, -2),
                ("KeyboardKeycode", "oa{sv}iu", 29, 1),
                ("PointerMotionAbsolute", "oa{sv}udd", 17, 0, 0),
                ("PointerButton", "oa{sv}iu", 272, 1),
                ("PointerButton", "oa{sv}iu", 272, 0),
                ("KeyboardKeycode", "oa{sv}iu", 29, 0),
            ])
        assert self.events == events, self.events


def run(binary):
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    for name in (PORTAL + "Desktop", LOGIN):
        assert bus.request_name(name, dbus.bus.NAME_FLAG_DO_NOT_QUEUE) == 1
    env = dict(os.environ, DBUS_SYSTEM_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"])
    for mode in ("view", "control", "cancel", "partial", "no-size", "two", "locked", "revoked"):
        backend = Backend(mode)
        handler = backend.handle
        bus.add_message_filter(handler)
        loop = GLib.MainLoop()
        with subprocess.Popen([binary, mode], env=env) as child:
            def check():
                if child.poll() is None:
                    return True
                loop.quit()
                return False
            GLib.timeout_add(25, check)
            loop.run()
            assert not backend.error, backend.error
            assert child.returncode == 0, mode
            backend.verify()
        bus.remove_message_filter(handler)
        print("PASS portal", mode, flush=True)


if __name__ == "__main__":
    if len(sys.argv) == 2:
        subprocess.run(["dbus-run-session", "--", sys.executable, __file__,
                        "--private", sys.argv[1]], check=True, timeout=30)
    elif len(sys.argv) == 3 and sys.argv[1] == "--private":
        run(sys.argv[2])
    else:
        sys.exit("Usage: verify.py PATH_TO_TEST_CLIENT")
