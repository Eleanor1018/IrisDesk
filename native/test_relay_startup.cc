// After scripts/native.py, from the repository root:
// c++ -std=c++17 -I.native/minirtc/src -I.native/minirtc/src/qos native/test_relay_startup.cc -o test_relay_startup
#ifdef NDEBUG
#undef NDEBUG  // Keep the regression checks active with release compiler flags.
#endif

#include "media/resolution_adapter/video_resolution_limit.h"
#include "transport/desktop_startup.h"

#include <cassert>

namespace {
using Startup = minirtc::DesktopStartup;

void expect(Startup::Limit actual, Startup::Limit expected) {
  assert(actual.pixels == expected.pixels);
  assert(actual.bytes == expected.bytes);
}

// The sender fits once while preparing the IDR and again on queue admission.
auto fitted(int width, int height, Startup::Limit limit) {
  auto [w, h] = minirtc::FitVideoResolution(width, height, 0, 0, {}, limit.pixels);
  return minirtc::FitVideoResolution(width, height, w, h, {}, limit.pixels);
}
}  // namespace

int main() {
  constexpr int rate = 4'000'000;
  constexpr int rtt = 420;
  constexpr int pixels = 960 * 540;
  const auto capped = Startup::InitialLimit(true, rate, rtt);
  expect(capped, Startup::kVeryWeak);
  assert(fitted(640, 384, capped) == std::make_pair(462, 278));

  for (auto [width, height] : {std::pair{640, 384}, {960, 540}, {384, 640}, {540, 960}}) {
    auto limit = Startup::InitialLimit(true, rate, rtt, width * height);
    assert(fitted(width, height, limit) == std::make_pair(width, height));
    assert(limit.bytes == 14 * 1024);
  }
  expect(Startup::InitialLimit(true, 800'000, 90, pixels), {pixels, 22 * 1024});
  expect(Startup::InitialLimit(true, rate, 89, pixels), Startup::kRelay);

  // Never raise the limit on a direct path, a weak or unknown allocation,
  // a large desktop, or when the controller withholds a probe.
  expect(Startup::InitialLimit(false, rate, 20, pixels), {});
  expect(Startup::InitialLimit(false, rate, rtt, pixels), capped);
  expect(Startup::InitialLimit(true, 799'999, 90, pixels), Startup::kWeak);
  for (int bps : {0, 250'000, 799'999})
    expect(Startup::InitialLimit(true, bps, rtt, pixels), capped);
  for (int source : {0, pixels + 1, 1920 * 1080, 3840 * 2160})
    expect(Startup::InitialLimit(true, rate, rtt, source), capped);

  // A failed speculative IDR restores the unmodified RTT tier exactly once.
  auto trial = Startup::InitialLimit(true, rate, rtt, pixels);
  assert(trial.RestoreAfterProbe());
  expect(trial, capped);
  assert(fitted(960, 540, trial) == std::make_pair(480, 270));
  assert(!trial.RestoreAfterProbe());

  // A receiver refresh during startup immediately restores the RTT cap.
  Startup startup;
  startup.limit = Startup::InitialLimit(true, rate, rtt, pixels);
  startup.OnQueued(1000, pixels, 1024, rate, rtt);
  assert(!startup.limit.RestoreAfterProbe());
  startup.RequestRetry(1500);
  assert(startup.retry);
  startup.StepDown(capped);
  expect(startup.limit, capped);
}
