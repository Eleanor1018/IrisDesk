// After scripts/native.py, from the repository root on Apple silicon:
// M=.native/minirtc
// c++ -std=c++17 -I$M/src -I$M/src/common -I$M/src/qos native/test_relay_probe.cc $M/build/macosx/arm64/release/libminirtc.a -o test_relay_probe
#ifdef NDEBUG
#undef NDEBUG
#endif

#include "qos/probe_controller.h"

#include <cassert>

namespace {
using namespace minirtc::webrtc;
using Cause = BandwidthLimitedCause;

// A quiet desktop enters ALR before its first relay probe. All times below
// are relative to the last cluster, including the ordinary five-second timer.
struct Relay {
  ProbeController sender;
  ProbeClusterConfig probe;
  double rate_fraction = 1.0;

  Relay() {
    const auto start = Timestamp::Seconds(10);
    sender.SetRelayPath(true);
    sender.EnablePeriodicAlrProbing(true);
    sender.SetAlrStartTime(start);
    sender.OnVideoPacketSent();
    const auto ready = sender.SetBitrates(DataRate::KilobitsPerSec(100),
                                          DataRate::KilobitsPerSec(4000),
                                          DataRate::KilobitsPerSec(80000), start);
    assert(ready.empty());
    const auto initial = sender.OnNetworkAvailability({start, true});
    assert(initial.size() == 1);
    probe = initial.front();
  }

  Timestamp at(int ms) const { return probe.at_time + TimeDelta::Millis(ms); }
  DataRate rate() const { return probe.target_data_rate * rate_fraction; }

  void report(int ms, int rtt = 30, int lost = 0, bool delay_overuse = false) {
    sender.SetTransportLossSample(100, lost);
    sender.OnTransportFeedback(at(ms), TimeDelta::Millis(rtt));
    sender.OnProbeHealthFeedback(at(ms), at(ms - rtt), rate(), delay_overuse,
                                 true, DataSize::Bytes(1200));
  }

  void estimate(int ms, Cause cause = Cause::kDelayBasedLimited) {
    assert(sender.SetEstimatedBitrate(rate(), cause, at(ms)).empty());
  }

  std::vector<ProbeClusterConfig> poll(int ms, bool pending = true) {
    return sender.Process(at(ms), false, false, false, pending);
  }

  void begin(bool adopt = true) {
    sender.OnProbeSent(probe.id, at(0));
    report(100);
    sender.OnProbeResult(probe.id);
    assert(sender.IsProbeResultReady(probe.id, at(100)));
    estimate(100);
    if (adopt) sender.OnProbeResultAdopted(probe.id, at(100), rate());
  }

  void measure(bool adopt = true) {
    begin(adopt);
    for (int ms = 200; ms <= 2000; ms += 100) report(ms);
    assert(poll(2000).empty());  // Only 1.9 seconds since adoption.
    report(2100);
  }

  void advance(int ms, bool pending = true) {
    report(ms);
    const auto next = poll(ms, pending);
    assert(next.size() == 1);
    assert(next.front().target_data_rate == rate() * 1.5);
    probe = next.front();
    assert(poll(1, pending).empty());
  }
};
}  // namespace

int main() {
  Relay healthy;
  for (int i = 0; i < 4; ++i) {
    healthy.measure();
    healthy.advance(2700);
  }
  healthy.measure();
  healthy.report(2700);
  assert(healthy.poll(2700).empty());
  healthy.advance(5000);

  Relay idle;
  idle.measure();
  idle.report(2700);
  assert(idle.poll(2700, false).empty());
  idle.advance(5000, false);

  // A successful first measurement ends startup retries. A subsequent
  // result that the estimator never adopted cannot accelerate discovery.
  idle.measure(false);
  idle.report(2700);
  assert(idle.poll(2700).empty());
  idle.advance(5000);

  Relay slow;
  slow.measure();
  slow.report(2700, 76);
  assert(slow.poll(2700).empty());
  slow.advance(5000);

  Relay loss;
  loss.measure();
  loss.report(2700, 30, 1);
  assert(loss.poll(2700).empty());
  loss.advance(5000);

  Relay sparse;
  sparse.measure();
  sparse.report(2700);
  sparse.sender.SetTransportLossSample(19, 0);
  assert(sparse.poll(2700).empty());
  sparse.advance(5000);

  Relay limited;
  limited.rate_fraction = 0.6;
  limited.measure();
  limited.report(2700);
  assert(limited.poll(2700).empty());
  limited.advance(5000);

  // Loss after adoption starts the 15-second hold at the time of the drop.
  Relay failed;
  failed.begin();
  failed.rate_fraction = 0.6;
  failed.report(500, 30, 20);
  failed.estimate(500);
  for (int ms : {2700, 5000, 15499}) {
    failed.report(ms);
    assert(failed.poll(ms).empty());
  }
  failed.report(15500);
  const auto recovery = failed.poll(15500);
  assert(recovery.size() == 1 && recovery.front().target_data_rate == failed.rate() * 1.2);

  Relay stale;
  stale.measure();
  assert(stale.poll(2350).empty());  // Last transport feedback is 250 ms old.
  stale.advance(5000);

  Relay overloaded;
  overloaded.measure();
  overloaded.report(2700);
  overloaded.estimate(2700, Cause::kDelayBasedLimitedDelayIncreased);
  assert(overloaded.poll(2700).empty());
  overloaded.estimate(2800, Cause::kLossLimitedBweIncreasing);
  assert(overloaded.poll(2800).empty());
  overloaded.estimate(5000);
  overloaded.advance(5000);

  // Feedback returning after a gap cannot vouch for the missing interval.
  for (int resume : {2100, 2700}) {
    Relay gap;
    gap.begin();
    gap.report(500);
    gap.report(resume);
    assert(gap.poll(resume).empty());
    gap.advance(5000);
  }

  // Overuse in ALR disqualifies early probing even after delay settles.
  Relay delayed;
  delayed.begin();
  for (int ms = 200; ms <= 2100; ms += 100)
    delayed.report(ms, 30, 0, /*delay_overuse=*/ms <= 500);
  delayed.report(2700);
  assert(delayed.poll(2700).empty());
  delayed.advance(5000);
}
