#pragma once

#include "viewer.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <deque>
#include <future>
#include <memory>
#include <mutex>
#include <optional>
#include <utility>
#include <vector>

namespace iris::linux_capture {

struct Monitor {
  uint32_t node = 0, source = 0;
  uint64_t serial = 0;
  int width = 0, height = 0; // Compositor coordinates, not PipeWire pixels.

  static constexpr uint32_t keyboard_and_pointer = 1u | 2u;
  bool can_control(uint32_t devices) const {
    return devices == keyboard_and_pointer && node && node != UINT32_MAX &&
           source == 1 && width > 0 && height > 0;
  }
};

struct PortalEvent {
  int kind, a, b, c, d;

  bool valid() const {
    const bool point = a >= 0 && a <= 65535 && b >= 0 && b <= 65535;
    switch (kind) {
    case IRIS_EVENT_RELEASE_ALL:
    case IRIS_EVENT_SCROLL:
      return true;
    case IRIS_EVENT_MOTION:
      return point;
    case IRIS_EVENT_BUTTON:
      return point && c >= 1 && c <= 3 && (d == 0 || d == 1);
    case IRIS_EVENT_KEY:
      return a > 0 && a <= 247 && (b == 0 || b == 1);
    case IRIS_EVENT_TEXT:
      return a >= 0x20 && a <= 0x10ffff && !(a >= 0x7f && a < 0xa0) &&
             !(a >= 0xd800 && a <= 0xdfff);
    default:
      return false;
    }
  }
};

// Only the session thread enqueues. A bounded queue keeps logind and D-Bus
// calls off the network loop. Motion is replaceable, keys and buttons are not.
class PortalQueue {
  using Clock = std::chrono::steady_clock;
  struct Item {
    PortalEvent event;
    Clock::time_point queued;
    std::unique_ptr<std::promise<bool>> receipt;
  };
  std::mutex mutex_;
  std::deque<Item> queue_;
  // Text expands into one portal event per scalar, while a mobile paste can
  // contain up to 16 KiB. Keep an independent budget for real key releases.
  size_t text_count_ = 0;
  std::optional<Clock::time_point> text_progress_;
  std::atomic<bool> blocked_{false};

  void clear() {
    queue_.clear();
    text_count_ = 0;
    text_progress_.reset();
  }

  void block() {
    clear();
    blocked_ = true;
    // Fail closed for input only. The next session tick also waits on a
    // release receipt and informs the viewer that control was revoked.
    queue_.push_back({{IRIS_EVENT_RELEASE_ALL, 0, 0, 0, 0}, Clock::now(), nullptr});
  }

public:
  bool blocked() const { return blocked_; }

  bool pending() {
    std::lock_guard<std::mutex> lock(mutex_);
    return !queue_.empty();
  }

  bool push(PortalEvent event, Clock::time_point now = Clock::now()) {
    if (!event.valid())
      return false;
    std::lock_guard<std::mutex> lock(mutex_);
    if (blocked_)
      return true; // Ignore packets already in flight after local revocation.
    if (event.kind == IRIS_EVENT_RELEASE_ALL)
      clear(); // Do not replay pending input after loss of viewer focus.
    if (event.kind == IRIS_EVENT_MOTION && !queue_.empty() &&
        queue_.back().event.kind == IRIS_EVENT_MOTION)
      queue_.pop_back();
    if (event.kind == IRIS_EVENT_TEXT) {
      if (text_count_ >= 16 * 1024) {
        block();
        return true;
      }
      ++text_count_;
    } else if (queue_.size() - text_count_ >= 512) {
      // A tab/newline-only paste consists entirely of key events.
      block();
      return true;
    }
    queue_.push_back({event, now, nullptr});
    return true;
  }

  // Called only by the session thread while new remote input is gated.
  // The worker may already be inside a Notify* call. Its next dispatch must
  // finish releasing those controls before a local consent dialog can open.
  std::future<bool> discard_and_release() {
    auto done = std::make_unique<std::promise<bool>>();
    auto receipt = done->get_future();
    std::lock_guard<std::mutex> lock(mutex_);
    clear();
    queue_.push_back({{IRIS_EVENT_RELEASE_ALL, 0, 0, 0, 0}, Clock::now(), std::move(done)});
    return receipt;
  }

  template <class Sink, class Now = decltype(&Clock::now)>
  bool drain(Sink &sink, Now now = &Clock::now) {
    const auto end = now() + std::chrono::milliseconds(5);
    do {
      std::unique_lock<std::mutex> lock(mutex_);
      if (queue_.empty())
        break;
      // Only consecutive text scalars can share progress. A stalled
      // dispatch must not buy a fresh second when it eventually returns,
      // and real keys, clicks and scrolls always keep their own deadline.
      const auto start = now();
      const auto &front = queue_.front();
      auto since = front.queued;
      if (front.event.kind == IRIS_EVENT_TEXT && text_progress_)
        since = std::max(since, *text_progress_);
      if (front.event.kind != IRIS_EVENT_RELEASE_ALL &&
          start - since > std::chrono::seconds(1))
        block();
      auto item = std::move(queue_.front());
      queue_.pop_front();
      text_progress_.reset();
      if (item.event.kind == IRIS_EVENT_TEXT) {
        --text_count_;
        if (!queue_.empty() && queue_.front().event.kind == IRIS_EVENT_TEXT)
          text_progress_ = start;
      }
      lock.unlock();
      const bool ok = sink.dispatch(item.event);
      if (item.receipt)
        item.receipt->set_value(ok);
      if (!ok)
        return false;
    } while (now() < end);
    return true;
  }
};

// Per-session pressed state lives on the portal worker. The sink below is
// either the granted RemoteDesktop session or a display-free test recorder.
class PortalInput {
  struct Press {
    int kind, code;
  };
  std::vector<Press> held_;
  std::optional<PortalEvent> pointer_;

  template <class Sink>
  bool change(Sink &out, const Monitor &monitor, const PortalEvent &e, int code, bool down) {
    const Press key{e.kind, code};
    const auto it = std::find_if(held_.begin(), held_.end(), [&](Press other) {
      return key.kind == other.kind && key.code == other.code;
    });
    if ((it != held_.end()) == down)
      return true;
    if (e.kind == IRIS_EVENT_BUTTON && !position(out, monitor, e))
      return false;
    if (!out.change(key.kind, key.code, down))
      return false;
    if (down)
      held_.push_back(key);
    else
      held_.erase(it);
    return true;
  }

  template <class Sink>
  bool position(Sink &out, const Monitor &monitor, const PortalEvent &e) {
    // Absolute motion is stream-relative. Adding the monitor's position
    // here would direct clicks outside the selected logical display.
    if (!out.motion(monitor.node, e.a * (monitor.width - 1.0) / 65535.0,
                    e.b * (monitor.height - 1.0) / 65535.0))
      return false;
    pointer_ = e;
    return true;
  }

public:
  template <class Sink> bool release(Sink &out, bool keyboard_only = false) {
    for (auto i = held_.size(); i > 0; --i) {
      const Press key = held_[i - 1];
      if (keyboard_only && key.kind == IRIS_EVENT_BUTTON)
        continue;
      if (!out.change(key.kind, key.code, false))
        return false;
      held_.erase(held_.begin() + (i - 1));
    }
    return true;
  }

  template <class Sink>
  bool dispatch(Sink &out, const Monitor &monitor, const PortalEvent &e) {
    if (!e.valid())
      return false;
    switch (e.kind) {
    case IRIS_EVENT_RELEASE_ALL:
      pointer_.reset();
      return release(out);
    case IRIS_EVENT_MOTION:
      return position(out, monitor, e);
    case IRIS_EVENT_BUTTON:
      return change(out, monitor, e, e.c, e.d);
    case IRIS_EVENT_SCROLL:
      // Axis notifications carry no stream. Re-anchor the pointer to the
      // selected stream first, or wait for a position from the viewer.
      if (!pointer_ || (!e.a && !e.b))
        return true;
      return position(out, monitor, *pointer_) &&
             (!e.a || out.axis(1u, std::clamp(e.a, -32, 32))) &&
             (!e.b || out.axis(0u, std::clamp(e.b, -32, 32)));
    case IRIS_EVENT_KEY:
      return change(out, monitor, e, e.a, e.b);
    case IRIS_EVENT_TEXT: {
      // Never let a committed character become a shortcut. Latin-1 keysyms
      // are direct, other Unicode keysyms use the XKB Unicode namespace.
      const int symbol = e.a <= 0xff ? e.a : (0x01000000 | e.a);
      return release(out, true) && change(out, monitor, e, symbol, true) &&
             change(out, monitor, e, symbol, false);
    }
    default:
      return false;
    }
  }
};
} // namespace iris::linux_capture
