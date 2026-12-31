#pragma once

#include "capture_timing.hpp"

#include <systemd/sd-bus.h>

#include <atomic>
#include <memory>
#include <optional>
#include <string>
#include <string_view>

namespace iris::linux_capture {
using Callback = void (*)(void *, const unsigned char *, int, int);
struct PortalEvent;

struct Capture {
  iris::capture::Timing timing;
  virtual ~Capture() = default;
  virtual int status() const = 0;
  virtual bool input(const PortalEvent &) { return false; }
};

// Each backend pins the logind session before capture. A desktop switch must
// not silently reassign the stream to another session selected by /session/auto.
class Session {
  std::unique_ptr<sd_bus, decltype(&sd_bus_unref)> bus_{nullptr, sd_bus_unref};
  std::string path_ = "/org/freedesktop/login1/session/auto";
  bool property(const char *name, bool expected) const;
  std::optional<std::string> text(const char *name) const;

public:
  bool open(std::string_view kind, std::string_view display = {});
  bool unlocked() const;
  std::string_view path() const { return path_; }
};

std::unique_ptr<Capture> start_wayland(int fps, Callback frame, void *user, bool control);
} // namespace iris::linux_capture
