#if defined(__linux__) && !defined(__ANDROID__)
#include "portal_linux.hpp"

#include <fcntl.h>
#include <linux/input-event-codes.h>
#include <systemd/sd-id128.h>

namespace iris::linux_capture {
namespace {
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;
constexpr auto kPortal = "org.freedesktop.portal.Desktop";
constexpr auto kPath = "/org/freedesktop/portal/desktop";
constexpr auto kCast = "org.freedesktop.portal.ScreenCast";
constexpr auto kDesktop = "org.freedesktop.portal.RemoteDesktop";
constexpr auto kRequest = "org.freedesktop.portal.Request";
constexpr auto kSession = "org.freedesktop.portal.Session";

// Each visitor consumes exactly one variant. Unknown portal extensions can
// be skipped without ever accepting additional streams or source types.
template <typename Visit>
bool dictionary(sd_bus_message *m, Visit visit) {
  if (sd_bus_message_enter_container(m, 'a', "{sv}") <= 0)
    return false;
  int more;
  while ((more = sd_bus_message_enter_container(m, 'e', "sv")) > 0) {
    const char *key = nullptr;
    if (sd_bus_message_read(m, "s", &key) <= 0 || !visit(std::string_view(key)) ||
        sd_bus_message_exit_container(m) < 0)
      return false;
  }
  return more == 0 && sd_bus_message_exit_container(m) >= 0;
}

bool read_monitor(sd_bus_message *m, Monitor &monitor) {
  if (sd_bus_message_enter_container(m, 'v', "a(ua{sv})") <= 0 ||
      sd_bus_message_enter_container(m, 'a', "(ua{sv})") <= 0 ||
      sd_bus_message_enter_container(m, 'r', "ua{sv}") <= 0 ||
      sd_bus_message_read(m, "u", &monitor.node) <= 0 ||
      !monitor.node || monitor.node == UINT32_MAX)
    return false;
  const bool valid = dictionary(m, [&](std::string_view key) {
    if (key == "source_type")
      return !monitor.source && sd_bus_message_read(m, "v", "u", &monitor.source) > 0 &&
             monitor.source == 1;
    if (key == "size")
      return !monitor.width && sd_bus_message_read(m, "v", "(ii)", &monitor.width,
                                                    &monitor.height) > 0 &&
             monitor.width > 0 && monitor.height > 0;
    if (key == "pipewire-serial")
      return !monitor.serial && sd_bus_message_read(m, "v", "t", &monitor.serial) > 0 &&
             monitor.serial != 0;
    return sd_bus_message_skip(m, "v") > 0;
  });
  return valid && sd_bus_message_exit_container(m) >= 0 &&
         sd_bus_message_at_end(m, 0) > 0 && sd_bus_message_exit_container(m) >= 0 &&
         sd_bus_message_exit_container(m) >= 0;
}
} // namespace

int Portal::signal(sd_bus_message *m, void *opaque, sd_bus_error *) {
  auto &portal = *static_cast<Portal *>(opaque);
  const char *path = sd_bus_message_get_path(m);
  if (!path)
    return 0;
  if (sd_bus_message_is_signal(m, kRequest, "Response") &&
      portal.pending_ == path && !portal.response_)
    portal.response_.reset(sd_bus_message_ref(m));
  if (sd_bus_message_is_signal(m, kSession, "Closed") && portal.session_ == path)
    portal.closed_ = true;
  if (sd_bus_message_is_signal(m, "org.freedesktop.DBus", "NameOwnerChanged")) {
    const char *name = nullptr, *previous = nullptr, *current = nullptr;
    if (sd_bus_message_read(m, "sss", &name, &previous, &current) > 0 &&
        kPortal == std::string_view(name) && portal.owner_ == previous)
      portal.closed_ = true;
  }
  return 0;
}

bool Portal::connect_bus() {
  sd_bus *connection = nullptr;
  if (stopping_ || sd_bus_open_user(&connection) < 0)
    return false;
  bus_.reset(connection);
  // Activate the portal, then pin its unique name for calls and responses.
  uint32_t version = 0;
  if (stopping_ || sd_bus_set_method_call_timeout(connection, 1500000) < 0 ||
      sd_bus_get_property_trivial(connection, kPortal, kPath, kCast, "version",
                                  nullptr, 'u', &version) < 0 || !version || stopping_)
    return false;
  sd_bus_message *raw = nullptr;
  if (sd_bus_call_method(connection, "org.freedesktop.DBus", "/org/freedesktop/DBus",
                         "org.freedesktop.DBus", "GetNameOwner", nullptr, &raw,
                         "s", kPortal) < 0)
    return false;
  Message reply(raw, sd_bus_message_unref);
  const char *unique = nullptr;
  if (sd_bus_message_read(raw, "s", &unique) <= 0 || *unique != ':')
    return false;
  owner_ = unique;
  return !stopping_ &&
         sd_bus_match_signal(connection, nullptr, unique, nullptr, kRequest,
                             "Response", signal, this) >= 0 &&
         !stopping_ &&
         sd_bus_match_signal(connection, nullptr, unique, nullptr, kSession,
                             "Closed", signal, this) >= 0 &&
         !stopping_ &&
         sd_bus_add_match(connection, nullptr,
                          "type='signal',sender='org.freedesktop.DBus',"
                          "interface='org.freedesktop.DBus',member='NameOwnerChanged',"
                          "arg0='org.freedesktop.portal.Desktop'", signal, this) >= 0;
}

bool Portal::active() {
  while (!closed_ && (releasing_ ? Clock::now() < deadline_ : !stopping_)) {
    int count = sd_bus_process(bus_.get(), nullptr);
    if (count <= 0)
      return count == 0;
  }
  return false;
}

template <typename... Args>
Portal::Message Portal::call(const char *interface, const char *method,
                            const char *signature, Args... args) {
  sd_bus_message *raw = nullptr;
  if (!active() || sd_bus_call_method(bus_.get(), owner_.c_str(), kPath, interface,
                                      method, nullptr, &raw, signature, args...) < 0)
    return {nullptr, sd_bus_message_unref};
  return {raw, sd_bus_message_unref};
}

// Method replies contain a Request path, not the user's answer. Poll its
// Response separately so cancellation closes an outstanding chooser.
bool Portal::wait(Message handle) {
  const char *path = nullptr;
  if (!handle || sd_bus_message_read(handle.get(), "o", &path) <= 0)
    return false;
  pending_ = path;
  response_.reset();
  auto check = Clock::now();
  while (Clock::now() < deadline_ && active()) {
    if (Clock::now() >= check) {
      if (!desktop_.unlocked())
        return false;
      check = Clock::now() + 100ms;
    }
    if (response_) {
      pending_.clear();
      uint32_t result = 0;
      return sd_bus_message_rewind(response_.get(), 1) >= 0 &&
             sd_bus_message_read(response_.get(), "u", &result) > 0 && !result;
    }
    if (sd_bus_wait(bus_.get(), 20000) < 0)
      return false;
  }
  return false;
}

bool Portal::select_monitor(bool control) {
  deadline_ = Clock::now() + 110s;
  sd_id128_t id;
  char token[SD_ID128_STRING_MAX];
  if (!connect_bus() || sd_id128_randomize(&id) < 0)
    return false;
  sd_id128_to_string(id, token);
  // In a combined session RemoteDesktop owns creation and Start. ScreenCast
  // supplies only SelectSources and OpenPipeWireRemote on that same handle.
  const auto *session_api = control ? kDesktop : kCast;
  if (!wait(call(session_api, "CreateSession", "a{sv}", 2u, "handle_token", "s", token,
                 "session_handle_token", "s", token)))
    return false;
  auto *m = response_.get();
  if (!dictionary(m, [&](std::string_view key) {
        if (key != "session_handle")
          return sd_bus_message_skip(m, "v") > 0;
        const char *path = nullptr;
        // The portal API returns a string here, even though the value is a path.
        if (!session_.empty() || sd_bus_message_read(m, "v", "s", &path) <= 0 ||
            sd_bus_object_path_is_valid(path) <= 0)
          return false;
        session_ = path;
        return true;
      }) || session_.empty())
    return false;

  // No restore token, persistence, clipboard or touch device.
  const auto devices = std::string(token) + "_devices";
  if (control && !wait(call(kDesktop, "SelectDevices", "oa{sv}", session_.c_str(),
                            2u, "handle_token", "s", devices.c_str(), "types", "u",
                            Monitor::keyboard_and_pointer)))
    return false;
  const auto select = std::string(token) + "_select";
  const auto start = std::string(token) + "_start";
  if (!active())
    return false;
  uint32_t modes = 0;
  const bool embed = sd_bus_get_property_trivial(
      bus_.get(), owner_.c_str(), kPath, kCast, "AvailableCursorModes",
      nullptr, 'u', &modes) >= 0 && (modes & 2u);
  // sd-bus consumes exactly the declared number of dictionary entries.
  if (!wait(call(kCast, "SelectSources", "oa{sv}", session_.c_str(), embed ? 4u : 3u,
                 "handle_token", "s", select.c_str(), "types", "u", 1u,
                 "multiple", "b", 0, "cursor_mode", "u", 2u)) ||
      !wait(call(session_api, "Start", "osa{sv}", session_.c_str(), "", 1u,
                 "handle_token", "s", start.c_str())))
    return false;

  m = response_.get();
  uint32_t granted = 0;
  if (!dictionary(m, [&](std::string_view key) {
        if (key == "streams")
          return !monitor.node && read_monitor(m, monitor);
        if (key == "devices")
          return control && !granted && sd_bus_message_read(m, "v", "u", &granted) > 0 &&
                 granted == Monitor::keyboard_and_pointer;
        return sd_bus_message_skip(m, "v") > 0;
      }) || !monitor.node || !active() || !desktop_.unlocked() ||
      (control && !monitor.can_control(granted)))
    return false;
  control_ = control;
  return true;
}

int Portal::open_remote() {
  auto reply = call(kCast, "OpenPipeWireRemote", "oa{sv}", session_.c_str(), 0u);
  int fd = -1;
  if (!reply || sd_bus_message_read(reply.get(), "h", &fd) <= 0 || fd < 0 ||
      (control_ && sd_bus_set_method_call_timeout(bus_.get(), 200000) < 0))
    return -1;
  // The message owns its descriptor. PipeWire consumes the duplicate.
  return fcntl(fd, F_DUPFD_CLOEXEC, 3);
}

// Use the portal's D-Bus input path exclusively. Once ConnectToEIS is used
// Notify* calls would be invalid. A rejected call ends this capture.
template <typename... Args>
bool Portal::notify(const char *method, const char *signature, Args... args) {
  if (!control_ || !desktop_.unlocked() || !active())
    return false;
  return sd_bus_call_method(bus_.get(), owner_.c_str(), kPath, kDesktop,
                            method, nullptr, nullptr, signature, session_.c_str(),
                            0u, args...) >= 0;
}

bool Portal::motion(uint32_t stream, double x, double y) {
  return notify("NotifyPointerMotionAbsolute", "oa{sv}udd", stream, x, y);
}

bool Portal::change(int kind, int code, bool down) {
  const auto state = static_cast<uint32_t>(down);
  if (kind == IRIS_EVENT_BUTTON) {
    static constexpr int buttons[] = {0, BTN_LEFT, BTN_RIGHT, BTN_MIDDLE};
    return notify("NotifyPointerButton", "oa{sv}iu", buttons[code], state);
  }
  return notify(kind == IRIS_EVENT_KEY ? "NotifyKeyboardKeycode" : "NotifyKeyboardKeysym",
                "oa{sv}iu", code, state);
}

bool Portal::axis(uint32_t axis, int steps) {
  return notify("NotifyPointerAxisDiscrete", "oa{sv}ui", axis, steps);
}

void Portal::close(const std::string &path, const char *interface) {
  if (path.empty())
    return;
  sd_bus_message *request = nullptr;
  if (sd_bus_message_new_method_call(bus_.get(), &request, owner_.c_str(),
                                     path.c_str(), interface, "Close") >= 0) {
    Message message(request, sd_bus_message_unref);
    sd_bus_message_set_expect_reply(request, 0);
    sd_bus_send(bus_.get(), request, nullptr);
  }
}

Portal::~Portal() {
  // Only send key/button ups while the original session is still live and
  // unlocked. On revocation the compositor owns virtual device teardown.
  if (control_ && !closed_) {
    releasing_ = true;
    deadline_ = Clock::now() + 200ms;
    input_.release(*this);
  }
  close(pending_, kRequest);
  close(session_, kSession);
}
} // namespace iris::linux_capture
#endif
