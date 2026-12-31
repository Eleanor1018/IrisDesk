#pragma once
#include <minirtc.h>

namespace iris {
// MiniRTC reports inbound loss per media type. Both peers gate their own
// half of the exchange, covering video on the viewer and data in both directions.
inline bool text_path_ready(const MiniRtcNetTrafficStats &s) {
  const auto clean = [](float loss) { return loss >= 0 && loss < 0.02f; };
  return s.srtp_active && s.rtt_ms >= 0 && s.rtt_ms <= 150 &&
         clean(s.video_inbound_stats.loss_rate) &&
         clean(s.data_inbound_stats.loss_rate);
}
} // namespace iris
