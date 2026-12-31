// c++ -std=c++17 -I.native/minirtc/src/api native/test_text_path.cc -o test_text_path
#ifdef NDEBUG
#undef NDEBUG
#endif
#include "text_path.hpp"
#include <cassert>
#include <limits>

int main() {
  auto s = MiniRtcEmptyNetTrafficStats();
  s.srtp_active = true;
  assert(!iris::text_path_ready(s));
  s.rtt_ms = 150;
  assert(iris::text_path_ready(s));
  s.rtt_ms = 150.1;
  assert(!iris::text_path_ready(s));
  s.rtt_ms = 0;
  s.video_inbound_stats.loss_rate = 0.02f;
  assert(!iris::text_path_ready(s));
  s.video_inbound_stats.loss_rate = 0.01f;
  assert(iris::text_path_ready(s));
  s.data_inbound_stats.loss_rate = std::numeric_limits<float>::quiet_NaN();
  assert(!iris::text_path_ready(s));
  s.data_inbound_stats.loss_rate = 0;
  s.srtp_active = false;
  assert(!iris::text_path_ready(s));
}
