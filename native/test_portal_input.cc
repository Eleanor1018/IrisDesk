// Standalone C++17 regression test. No bus, display, portal or input devices.
#include "portal_input_linux.hpp"

#include <cassert>
#include <tuple>

namespace {
using namespace iris::linux_capture;
using namespace std::chrono_literals;
constexpr Monitor screen{73, 1, 0, 1440, 900};
constexpr PortalEvent blur{IRIS_EVENT_RELEASE_ALL, 0, 0, 0, 0};
constexpr PortalEvent ctrl{IRIS_EVENT_KEY, 29, 1, 0, 0};
constexpr PortalEvent press{IRIS_EVENT_BUTTON, 65535, 65535, 1, 1};
constexpr PortalEvent wheel{IRIS_EVENT_SCROLL, 50, -2, 0, 0};

struct Recorder {
  using Event = std::tuple<int, int, int>;
  std::vector<Event> events;
  PortalInput input;
  bool granted = true;

  bool dispatch(PortalEvent event) { return input.dispatch(*this, screen, event); }
  bool motion(uint32_t node, double x, double y) {
    assert(node == screen.node && x >= 0 && x < screen.width && y >= 0 && y < screen.height);
    if (!granted)
      return false;
    events.emplace_back(IRIS_EVENT_MOTION, int(x), int(y));
    return true;
  }
  bool change(int kind, int code, bool pressed) {
    if (!granted)
      return false;
    events.emplace_back(kind, code, pressed);
    return true;
  }
  bool axis(uint32_t axis, int steps) {
    events.emplace_back(IRIS_EVENT_SCROLL, axis, steps);
    return true;
  }
};

void permissions() {
  for (auto devices : {0u, 1u, 2u, 4u, 7u})
    assert(!screen.can_control(devices));
  assert(screen.can_control(3u));
  auto stream = screen;
  stream.source = 2;
  assert(!stream.can_control(3));
  stream = screen;
  stream.height = 0;
  assert(!stream.can_control(3));
  stream = screen;
  stream.node = 0;
  assert(!stream.can_control(3));
  Recorder out;
  out.granted = false;
  assert(!out.dispatch(press) && !out.dispatch(ctrl) && out.events.empty());
}

void pointer_and_focus() {
  Recorder out;
  assert(out.dispatch(wheel) && out.events.empty());
  assert(out.dispatch(ctrl) && out.dispatch(ctrl));
  assert(out.dispatch(press) && out.dispatch(press));
  assert(out.dispatch(wheel) && out.dispatch(blur) && out.dispatch(blur));
  assert(out.dispatch(wheel)); // No position after blur.
  assert((out.events == std::vector<Recorder::Event>{
      {IRIS_EVENT_KEY, 29, 1}, {IRIS_EVENT_MOTION, 1439, 899},
      {IRIS_EVENT_BUTTON, 1, 1}, {IRIS_EVENT_MOTION, 1439, 899},
      {IRIS_EVENT_SCROLL, 1, 32}, {IRIS_EVENT_SCROLL, 0, -2},
      {IRIS_EVENT_BUTTON, 1, 0}, {IRIS_EVENT_KEY, 29, 0}}));
}

void text() {
  Recorder out;
  assert(out.dispatch(ctrl));
  assert(out.dispatch({IRIS_EVENT_TEXT, 'A', 0, 0, 0}));
  assert(out.dispatch({IRIS_EVENT_TEXT, 0x96ea, 0, 0, 0}));
  assert((out.events == std::vector<Recorder::Event>{
      {IRIS_EVENT_KEY, 29, 1}, {IRIS_EVENT_KEY, 29, 0},
      {IRIS_EVENT_TEXT, 'A', 1}, {IRIS_EVENT_TEXT, 'A', 0},
      {IRIS_EVENT_TEXT, 0x010096ea, 1}, {IRIS_EVENT_TEXT, 0x010096ea, 0}}));
  for (int code : {-1, 0, 9, 10, 127, 0x80, 0x9f, 0xd800, 0xdfff, 0x110000})
    assert(!out.dispatch({IRIS_EVENT_TEXT, code, 0, 0, 0}));
}

void consent_barrier() {
  PortalQueue queue;
  Recorder out;
  assert(!queue.push({-1, 0, 0, 0, 0})); // Never accepted as viewer input.
  assert(queue.push(ctrl) && queue.push(press));
  struct CheckedSink {
    Recorder &out;
    PortalQueue &queue;
    std::future<bool> receipt;
    bool dispatch(PortalEvent e) {
      // Model a pause arriving while a key is in flight and a click is pending.
      if (e.kind == IRIS_EVENT_KEY)
        receipt = queue.discard_and_release();
      else
        assert(e.kind == IRIS_EVENT_RELEASE_ALL);
      assert(receipt.wait_for(0ms) == std::future_status::timeout);
      return out.dispatch(e);
    }
  } sink{out, queue, {}};
  assert(queue.drain(sink) && queue.drain(sink));
  assert(sink.receipt.wait_for(0ms) == std::future_status::ready && sink.receipt.get());
  assert((out.events == std::vector<Recorder::Event>{
      {IRIS_EVENT_KEY, 29, 1}, {IRIS_EVENT_KEY, 29, 0}}));

  // A late completion cannot satisfy another dialog. Denial propagates
  // through both the worker result and the waiting session's receipt.
  auto previous = queue.discard_and_release();
  assert(queue.drain(out));
  assert(out.dispatch(press));
  out.granted = false;
  auto failed = queue.discard_and_release();
  assert(previous.get());
  assert(failed.wait_for(0ms) == std::future_status::timeout);
  assert(!queue.drain(out));
  assert(failed.wait_for(0ms) == std::future_status::ready && !failed.get());
}

void paced_text() {
  PortalQueue queue;
  Recorder out;
  const PortalEvent character{IRIS_EVENT_TEXT, 'a', 0, 0, 0};
  for (int i = 0; i < 600; ++i)
    assert(queue.push(character));
  // The text budget must never crowd out a real key-up.
  assert(queue.push(ctrl));
  assert(queue.push({IRIS_EVENT_KEY, 29, 0, 0, 0}));
  while (queue.pending())
    assert(queue.drain(out));
  assert(!queue.blocked());
  assert(out.events.size() == 1202);
  assert(out.events.back() == Recorder::Event(IRIS_EVENT_KEY, 29, 0));

  assert(queue.push(ctrl) && queue.drain(out));
  assert(queue.push(character, std::chrono::steady_clock::now() - 1100ms));
  assert(queue.push(press));
  assert(queue.drain(out) && queue.blocked());
  assert(out.events.size() == 1204 && out.events.back() == Recorder::Event(IRIS_EVENT_KEY, 29, 0));
  assert(queue.push(press) && !queue.pending()); // Input is now gated.
  auto paused = queue.discard_and_release();
  assert(queue.drain(out) && paused.get()); // Consent barrier still works.
  assert(out.events.size() == 1204);

  PortalQueue saturated;
  for (int i = 0; i <= 16 * 1024; ++i)
    assert(saturated.push(character));
  assert(saturated.blocked() && saturated.drain(out));
  assert(out.events.size() == 1204);
}

void text_progress() {
  struct SlowPortal {
    std::chrono::steady_clock::time_point at{};
    int typed = 0, releases = 0;
    bool dispatch(PortalEvent event) {
      if (event.kind == IRIS_EVENT_TEXT)
        ++typed;
      else {
        assert(event.kind == IRIS_EVENT_RELEASE_ALL);
        ++releases;
      }
      at += 600ms;
      return true;
    }
  } sink;
  auto now = [&] { return sink.at; };
  const PortalEvent character{IRIS_EVENT_TEXT, 'a', 0, 0, 0};
  PortalQueue queue;
  for (int i = 0; i < 4; ++i)
    assert(queue.push(character, now()));
  // At a slow but steady 600 ms per scalar, draining takes over 2 s.
  while (queue.pending())
    assert(queue.drain(sink, now));
  assert(sink.typed == 4 && sink.releases == 0 && !queue.blocked());
  assert(queue.push(character, now()) && queue.push(character, now()));
  assert(queue.drain(sink, now));
  sink.at += 500ms; // 1100 ms without progress.
  assert(queue.drain(sink, now));
  assert(sink.typed == 5 && sink.releases == 1 && queue.blocked());

  PortalQueue mixed;
  assert(mixed.push(character, now()) && mixed.push(character, now()));
  assert(mixed.push(press, now()));
  while (mixed.pending())
    assert(mixed.drain(sink, now));
  // A click behind the text must never inherit the extended deadline.
  assert(sink.typed == 7 && sink.releases == 2 && mixed.blocked());

  PortalQueue tabs;
  for (int i = 0; i < 600; ++i)
    assert(tabs.push({IRIS_EVENT_KEY, 15, i % 2, 0, 0}, now()));
  assert(tabs.blocked() && tabs.drain(sink, now) && sink.releases == 3);
}

void backlog() {
  PortalQueue queue;
  Recorder out;
  assert(!queue.push({IRIS_EVENT_MOTION, -1, 0, 0, 0}));
  assert(!queue.push({IRIS_EVENT_BUTTON, 0, 0, 4, 1}));
  assert(!queue.push({IRIS_EVENT_KEY, 248, 1, 0, 0}));
  for (int i = 0; i < 1024; ++i)
    assert(queue.push({IRIS_EVENT_MOTION, i, i, 0, 0}));
  assert(queue.drain(out) && out.events.size() == 1);
  for (int i = 0; i < 512; ++i)
    assert(queue.push(ctrl));
  assert(queue.push(press) && queue.blocked());
  assert(queue.drain(out) && out.events.size() == 1);
  PortalQueue stale;
  assert(stale.push(press, std::chrono::steady_clock::now() - 2s));
  assert(stale.drain(out) && stale.blocked() && out.events.size() == 1);
}
} // namespace

int main() {
  permissions();
  pointer_and_focus();
  text();
  consent_barrier();
  backlog();
  paced_text();
  text_progress();
}
