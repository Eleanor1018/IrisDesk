// Only run against the fixture's two private, simulated D-Bus services.
#include "portal_linux.hpp"
#include <cassert>
#include <cstdlib>
#include <cstring>

using namespace iris::linux_capture;

int main(int argc, char **argv) {
  const char *system = std::getenv("DBUS_SYSTEM_BUS_ADDRESS");
  const char *user = std::getenv("DBUS_SESSION_BUS_ADDRESS");
  if (argc != 2 || !system || !user || std::strcmp(system, user) != 0)
    return 2;
  const std::string_view mode(argv[1]);
  std::atomic<bool> stopping{false};
  Session desktop;
  assert(desktop.open("wayland"));
  Portal portal(stopping, desktop);
  const bool granted = portal.select_monitor(mode != "view");
  if (mode == "cancel" || mode == "partial" || mode == "two" || mode == "no-size") {
    assert(!granted);
    return 0;
  }
  assert(granted && portal.monitor.node == 17);
  const PortalEvent key{IRIS_EVENT_KEY, 29, 1, 0, 0};
  if (mode == "view") {
    assert(!portal.dispatch(key));
    return 0;
  }
  assert(portal.dispatch({IRIS_EVENT_MOTION, 65535, 65535, 0, 0}));
  if (mode == "locked" || mode == "revoked") {
    assert(!portal.dispatch(key));
    return 0;
  }
  assert(portal.dispatch({IRIS_EVENT_TEXT, 0x96ea, 0, 0, 0}));
  assert(portal.dispatch({IRIS_EVENT_SCROLL, 1, -2, 0, 0}));
  assert(portal.dispatch(key));
  assert(portal.dispatch({IRIS_EVENT_BUTTON, 0, 0, 1, 1}));
  // Deliberately leave both pressed, checking teardown over the real bus.
  stopping = true;
}
