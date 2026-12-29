// Link against the patched MiniRTC archive, as in desktop.yml.
#ifdef NDEBUG
#undef NDEBUG
#endif
#include "qos/probe_controller.h"

#include <cassert>

namespace {
using namespace minirtc::webrtc;
constexpr auto rate = DataRate::KilobitsPerSec(8000);
constexpr auto start = Timestamp::Seconds(10);
constexpr auto at(int ms) { return start + TimeDelta::Millis(ms); }

struct Desktop {
  ProbeController sender;
  ProbeClusterConfig initial;

  Desktop() {
    sender.EnablePeriodicAlrProbing(true);
    sender.SetAlrStartTime(start);
    sender.OnVideoPacketSent();
    assert(sender.SetBitrates(rate / 8, rate, rate * 12, start).empty());
    // There is no delivery evidence when ICE first selects the route.
    assert(sender.OnNetworkAvailability({start, true}).empty());
    assert(sender.Process(at(5)).empty());
    report(30, 14);
    const auto probes = sender.Process(at(30));
    assert(probes.size() == 1);
    initial = probes.front();
    assert(initial.target_data_rate == rate * 1.5);
    assert((initial.target_data_rate * initial.target_duration).bytes() == 22500);
  }

  void report(int ms, int rtt) {
    sender.OnTransportFeedback(at(ms), TimeDelta::Millis(rtt));
  }

  void receive(int ms, int bytes) {
    report(ms, 14);
    sender.OnProbeHealthFeedback(at(ms), at(ms - 14), initial.target_data_rate,
                                 false, true, DataSize::Bytes(bytes));
  }

  void measured() {
    sender.OnProbeResult(initial.id);
    receive(400, 0);
    assert(sender.SetEstimatedBitrate(initial.target_data_rate,
        BandwidthLimitedCause::kDelayBasedLimited, at(400)).empty());
  }
};
}  // namespace

int main() {
  Desktop queued;
  queued.report(4800, 1226);
  queued.report(5030, 1596);
  assert(queued.sender.Process(at(5030)).empty());
  queued.report(5100, 14);
  assert(queued.sender.Process(at(5100)).empty());
  assert(queued.sender.Process(at(5600)).empty()); // Stale feedback.
  queued.report(5650, 15);
  assert(queued.sender.Process(at(5650)).size() == 1);

  Desktop idle;
  idle.measured();
  idle.receive(5030, 0);
  assert(idle.sender.Process(at(5030)).empty());
  // Motion can return well after the original three-second recovery window.
  idle.receive(8010, 160000);
  assert(idle.sender.Process(at(8010)).size() == 1);

  Desktop sparse;
  sparse.measured();
  const auto near_target = DataRate::KilobitsPerSec(11990);
  assert(sparse.sender.SetEstimatedBitrate(near_target,
      BandwidthLimitedCause::kDelayBasedLimited, at(1500)).empty());
  sparse.receive(2000, 160000);
  sparse.report(5030, 14);
  assert(sparse.sender.Process(at(5030)).empty()); // Earlier activity expired.
  sparse.sender.SetMaxTotalAllocatedBitrate(rate);
  sparse.receive(5100, 1000);
  assert(sparse.sender.Process(at(5100)).empty()); // Respect a lower app cap.

  Desktop active;
  active.measured();
  active.receive(500, 30000);
  assert(active.sender.Process(at(500)).size() == 1);

  Desktop interrupted;
  interrupted.report(5020, 12);
  assert(interrupted.sender.OnNetworkAvailability({at(5021), false}).empty());
  interrupted.receive(5025, 160000); // In-flight report during outage.
  assert(interrupted.sender.OnNetworkAvailability({at(5030), true}).empty());
  assert(interrupted.sender.Process(at(5030)).empty());
  interrupted.report(5035, 11);
  interrupted.sender.OnTransportFeedback(at(5040), TimeDelta::PlusInfinity());
  assert(interrupted.sender.Process(at(5040)).empty());
  interrupted.report(5050, 0);
  assert(interrupted.sender.Process(at(5050)).size() == 1);
  interrupted.sender.OnVideoSendPaused(true);
  interrupted.sender.OnVideoSendPaused(false);
  interrupted.sender.OnVideoPacketSent();
  assert(interrupted.sender.Process(at(5060)).empty());
  interrupted.report(5070, 20);
  assert(interrupted.sender.Process(at(5070)).size() == 1);

  // Generic WebRTC senders that do not opt into the desktop policy.
  ProbeController generic(false);
  assert(generic.SetBitrates(rate / 8, rate, rate * 12, start).empty());
  const auto original = generic.OnNetworkAvailability({start, true});
  assert(original.size() == 2);
  assert(original.front().target_data_rate == rate * 3);
  assert(original.back().target_data_rate == rate * 6);
}
