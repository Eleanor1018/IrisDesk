#pragma once

#include "capture_linux.hpp"

#include <chrono>
#include <cstdint>

namespace iris::linux_capture {

// A private bus connection owns exactly one non-persistent ScreenCast session.
// Only the capture worker dispatches its callbacks.
class Portal {
  using Message = std::unique_ptr<sd_bus_message, decltype(&sd_bus_message_unref)>;
  std::unique_ptr<sd_bus, decltype(&sd_bus_flush_close_unref)> bus_{
      nullptr, sd_bus_flush_close_unref};
  Message response_{nullptr, sd_bus_message_unref};
  std::string owner_, session_, pending_;
  bool closed_ = false;
  const std::atomic<bool> &stopping_;
  Session &desktop_;
  std::chrono::steady_clock::time_point deadline_;

  static int signal(sd_bus_message *, void *, sd_bus_error *);
  bool connect_bus();
  void close(const std::string &path, const char *interface);
  template <typename... Args>
  Message call(const char *method, const char *signature, Args... args);
  bool wait(Message handle);

public:
  Portal(const std::atomic<bool> &stopping, Session &desktop)
      : stopping_(stopping), desktop_(desktop) {}
  ~Portal();

  uint32_t node = 0;
  uint64_t serial = 0;
  bool select_monitor();
  int open_remote();
  bool active();
};

} // namespace iris::linux_capture
