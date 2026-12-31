#pragma once

#include "capture.h"

#include <algorithm>
#include <chrono>
#include <mutex>

namespace iris::capture {
// One writer per capture worker. The session only samples at heartbeat rate.
// Never hold the lock during capture, conversion or the application callback.
class Timing {
  using Clock = std::chrono::steady_clock;
  std::mutex mutex_;
  IrisStageTiming timing_{};

public:
  void record(Clock::time_point start) {
    const uint64_t us = std::chrono::duration_cast<std::chrono::microseconds>(
        Clock::now() - start).count();
    std::lock_guard guard(mutex_);
    ++timing_.samples;
    timing_.total_us += us;
    timing_.max_us = std::max(timing_.max_us, us);
  }

  IrisStageTiming snapshot() {
    std::lock_guard guard(mutex_);
    return timing_;
  }
};
} // namespace iris::capture
