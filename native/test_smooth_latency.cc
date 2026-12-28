// After scripts/native.py, from the repository root:
// c++ -std=c++17 -I.native/minirtc/src -I.native/minirtc/src/common native/test_smooth_latency.cc -o test_smooth
#ifdef NDEBUG
#undef NDEBUG
#endif

#include "transport/desktop_admission.h"

#include <cassert>
#include <cstdio>

namespace {
using minirtc::DesktopAdmission;
using minirtc::webrtc::DataRate;
using minirtc::webrtc::TimeDelta;

constexpr DesktopAdmission smooth{true, true, false};
constexpr int64_t baseline_ms = 120;
constexpr auto rate = DataRate::KilobitsPerSec(4'000);
constexpr auto ms = [](int64_t delay) { return TimeDelta::Millis(delay); };

struct Result {
  int peak_ms = 0;
  int accepted = 0;
};

// Two seconds of steady captures and a 4 Mbit/s pacer. Each delta takes
// 32 ms to drain. This isolates admission from the adaptive encoder/GCC.
Result simulate(int64_t limit_ms) {
  Result result;
  int queue_ms = 0, previous_ms = 0;
  for (int frame = 0; frame < 120; ++frame) {
    const int now_ms = frame * 1000 / 60;
    queue_ms = std::max(0, queue_ms - (now_ms - previous_ms));
    previous_ms = now_ms;
    const auto available = DesktopAdmission::RemainingBytes(
        rate, ms(queue_ms), ms(queue_ms), limit_ms);
    // Production always permits progress below 20 ms, even for a large delta.
    if (queue_ms >= limit_ms || (queue_ms >= 20 && available < 16'000))
      continue;
    queue_ms += 32;
    ++result.accepted;
    result.peak_ms = std::max(result.peak_ms, queue_ms);
  }
  return result;
}
}  // namespace

int main() {
  static_assert(DesktopAdmission::kDefaultMs == baseline_ms);
  static_assert(smooth.LimitMs(60, 60, 17) == 50);
  static_assert(smooth.LimitMs(30, 60, 17) == 67);
  static_assert(smooth.LimitMs(24, 30, 33) == 84);
  static_assert(smooth.LimitMs(20, 30, 33) == 100);
  static_assert(smooth.LimitMs(15, 60, 17) == baseline_ms);
  static_assert(smooth.LimitMs(0, 60, 17) == baseline_ms);

  // Preserve text, healthy direct paths and protected recovery frames.
  static_assert(DesktopAdmission{false, true, false}.LimitMs(30, 30, 33) == baseline_ms);
  static_assert(DesktopAdmission{true, false, false}.LimitMs(60, 60, 17) == baseline_ms);
  static_assert(DesktopAdmission{true, true, true}.LimitMs(60, 60, 17) == baseline_ms);
  static_assert(smooth.LimitMs(60, 19, 17) == baseline_ms);
  for (int gap_ms : {-1, 0, 45, 67, 400})
    assert(smooth.LimitMs(60, 60, gap_ms) == baseline_ms);

  constexpr auto motion_ms = smooth.LimitMs(60, 60, 17);
  // Both the new and legacy budgets reserve the same 10% headroom.
  assert(DesktopAdmission::RemainingBytes(rate, ms(30), ms(5), baseline_ms) == 40'500);
  assert(DesktopAdmission::RemainingBytes(rate, ms(30), ms(5), motion_ms) == 9'000);
  assert(DesktopAdmission::RemainingBytes(rate, ms(50), ms(5), motion_ms) == 0);
  assert(DesktopAdmission::RemainingBytes(rate, ms(30), ms(120), motion_ms) == 0);
  assert(DesktopAdmission::RemainingBytes(DataRate::Zero(), ms(0), ms(0), motion_ms) == 0);
  assert(DesktopAdmission::RemainingBytes(
             DataRate::PlusInfinity(), ms(0), ms(0), motion_ms) == 0);

  const auto before = simulate(baseline_ms);
  const auto after = simulate(motion_ms);
  std::printf("Simulated peak queue %d -> %d ms, admitted %d -> %d of 120 captures\n",
              before.peak_ms, after.peak_ms, before.accepted, after.accepted);
  assert(after.peak_ms + 50 < before.peak_ms);
  assert(after.accepted >= before.accepted - 3);
}
