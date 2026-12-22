#pragma once

#include "capture_linux.hpp"
#include "portal_input_linux.hpp"

#include <chrono>
#include <cstdint>

namespace iris::linux_capture {

// A private bus connection owns one non-persistent session. Only the
// capture worker dispatches its signals, input and close requests.
class Portal {
  using Message = std::unique_ptr<sd_bus_message, decltype(&sd_bus_message_unref)>;
  std::unique_ptr<sd_bus, decltype(&sd_bus_flush_close_unref)> bus_{
      nullptr, sd_bus_flush_close_unref};
  Message response_{nullptr, sd_bus_message_unref};
  std::string owner_, session_, pending_;
  bool closed_ = false;
  bool control_ = false;
  bool releasing_ = false;
  PortalInput input_;
  const std::atomic<bool> &stopping_;
  Session &desktop_;
  std::chrono::steady_clock::time_point deadline_;

  static int signal(sd_bus_message *, void *, sd_bus_error *);
  bool connect_bus();
  void close(const std::string &path, const char *interface);
  template <typename... Args>
  Message call(const char *interface, const char *method, const char *signature, Args... args);
  bool wait(Message handle);

  friend class PortalInput;
  template <typename... Args>
  bool notify(const char *method, const char *signature, Args... args);
  bool motion(uint32_t stream, double x, double y);
  bool change(int kind, int code, bool down);
  bool axis(uint32_t axis, int steps);

public:
  Portal(const std::atomic<bool> &stopping, Session &desktop)
      : stopping_(stopping), desktop_(desktop) {}
  ~Portal();

  Monitor monitor;
  bool select_monitor(bool control);
  int open_remote();
  bool active();
  bool dispatch(const PortalEvent &event) {
    return control_ && input_.dispatch(*this, monitor, event);
  }
};

} // namespace iris::linux_capture
