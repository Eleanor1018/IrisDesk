// macOS, after building IrisDesk. Both direct ICE peers use this Mac's own IP.
// json=$(find "$HOME/.xmake/packages/n/nlohmann_json" -path '*/include/nlohmann/json.hpp' -print -quit)
// test_dir=$(mktemp -d)
// clang++ -std=c++17 -O1 -I"${json%/nlohmann/json.hpp}" -I.native/minirtc/src/api native/test_h264_refresh.cc \
//   -Lnative/out -liris_native -Wl,-rpath,"$PWD/native/out" -o "$test_dir/test_h264_refresh"
// "$test_dir/test_h264_refresh" "$(ipconfig getifaddr en0)"
// Exit 1 indicates stale pixels. Exit 2 indicates setup, backend or delivery failure.
#include <minirtc.h>
#include <nlohmann/json.hpp>

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <iostream>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace {
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;
using Marker = std::array<unsigned char, 96>;
constexpr int width = 1440, height = 900, side = 36;
constexpr int columns = 16, left = 432, top = 342;
constexpr int changes = 48, frames_per_change = 5;

int cell(int bit) {
  return (top + bit / columns * side) * width + left + bit % columns * side;
}

// Vary every marker, including on an otherwise idle desktop.
Marker marker(int index) {
  unsigned state = index + 1;
  Marker bits;
  for (auto &bit : bits) {
    state = state * 1664525u + 1013904223u;
    bit = state >> 31;
  }
  return bits;
}

struct Peer {
  MiniRtcPeerPtr *rtc{};
  bool sender{};
  std::mutex mutex;
  std::vector<std::string> signals;
  std::atomic<bool> connected{}, backend{}, failed{};
  std::atomic<int> decoded{}, expected{-1}, matched{-1};

  ~Peer() {
    if (rtc) {
      MiniRtcCloseDirectSession(rtc);
      MiniRtcDestroyPeer(&rtc);
    }
  }

  bool start(const char *ip, bool host) {
    MiniRtcParams c{};
    c.user_data = this;
    c.hardware_acceleration = sender = host;
    c.enable_srtp = c.disable_receiver_padding_probing = true;
    c.video_content_type = MiniRtcVideoContentTypeScreenContent;
    c.video_quality = MiniRtcVideoQualityHigh;
    c.video_frame_rate = 30;
    c.direct_start_bitrate_bps = 8000000;
    c.on_connection_status = [](auto status, auto, auto, void *ctx) {
      if (status == MiniRtcConnectionConnected) static_cast<Peer *>(ctx)->connected = true;
    };
    c.on_net_status_report = [](auto, auto, auto, const MiniRtcNetTrafficStats *s, auto, auto, void *ctx) {
      auto &p = *static_cast<Peer *>(ctx);
      if (p.sender ? std::string(s->video_encoder) == "VideoToolbox (H.264)"
                   : std::string(s->video_decoder) == "OpenH264 (H.264)") p.backend = true;
    };
    c.on_receive_video_frame = [](const MiniRtcVideoFrame *f, auto, auto, auto, auto, void *ctx) {
      auto &p = *static_cast<Peer *>(ctx);
      if (!f->data || f->width != width || f->height != height || f->size < width * height) return;
      int index = p.expected.load();
      auto bits = marker(index);
      ++p.decoded;
      const auto *luma = reinterpret_cast<const unsigned char *>(f->data);
      for (size_t j = 0; j < bits.size(); ++j) {
        const int center = cell(j) + (width + 1) * (side / 2);
        if ((luma[center] >= 126) != bits[j]) return;
      }
      p.matched = index;
    };
    rtc = MiniRtcCreatePeerWithVideoCodec(&c, nullptr, MiniRtcVideoCodecH264Only);
    MiniRtcDirectOptions o{sizeof(o), 1, host ? "host" : "viewer", host ? "viewer" : "host",
                           "test-refresh", ip, ip, !host, nullptr, nullptr, this};
    o.on_error = [](auto, void *ctx) { static_cast<Peer *>(ctx)->failed = true; };
    o.send_signal = [](const char *msg, size_t size, void *ctx) {
      auto &p = *static_cast<Peer *>(ctx);
      std::lock_guard lock(p.mutex);
      p.signals.emplace_back(msg, size);
      return 0;
    };
    return rtc && !MiniRtcAddVideoStream(rtc, "desktop") &&
           !MiniRtcInitDirectPeer(rtc, &o) && !MiniRtcStartDirectSession(rtc, !host);
  }

  // The direct sender and receiver use different signaling envelopes.
  void deliver(Peer &other) {
    std::vector<std::string> batch;
    {
      std::lock_guard lock(mutex);
      signals.swap(batch);
    }
    for (auto &s : batch) {
      auto m = nlohmann::json::parse(s);
      nlohmann::json wire{{"type", m.at("type")}, {"session_id", m.at("transmission_id")}};
      if (m.at("type") == "new_candidate") {
        wire["type"] = "candidate";
        wire["ufrag"] = m.at("ufrag");
        if (m.at("sdp") == "a=end-of-candidates\r\n") wire["end_of_candidates"] = true;
        else wire["candidate"] = m.at("sdp");
      } else wire["sdp"] = m.at("sdp");
      auto text = wire.dump();
      if (MiniRtcReceiveDirectSignal(other.rtc, text.data(), text.size())) failed = true;
    }
  }
};
}  // namespace

int main(int argc, char **argv) {
  MiniRtcConfigureLogging(MiniRtcLogOff, nullptr, nullptr);
  Peer host, viewer;
  if (argc != 2 || !host.start(argv[1], true) || !viewer.start(argv[1], false)) return 2;

  auto timeout = Clock::now() + 5s;
  while (!host.connected || !viewer.connected) {
    if (host.failed || viewer.failed || Clock::now() > timeout) return 2;
    host.deliver(viewer);
    viewer.deliver(host);
    std::this_thread::sleep_for(2ms);
  }
  if (MiniRtcUpdateVideoMinimums(host.rtc, "viewer", 6, 0, MiniRtcVideoQualityFloorHigh)) return 2;

  std::vector<unsigned char> image(width * height * 3 / 2, 128);
  std::fill_n(image.begin(), width * height, 230);
  MiniRtcVideoFrame f{};
  f.width = width;
  f.height = height;
  f.data = reinterpret_cast<const char *>(image.data());
  f.size = image.size();
  auto start = Clock::now();
  int hits = 0;
  for (int n = 0; n < changes; ++n) {
    auto bits = marker(n);
    for (size_t i = 0; i < bits.size(); ++i)
      for (int y = 0; y < side; ++y)
        std::fill_n(image.data() + cell(i) + y * width, side, bits[i] ? 218 : 34);
    viewer.expected = n;
    for (int j = 0; j < frames_per_change; ++j) {
      if (MiniRtcSendVideoFrameToPeer(host.rtc, &f, "desktop", "viewer", 6)) return 2;
      std::this_thread::sleep_until(start + 1000000us * (frames_per_change * n + j + 1) / 30);
    }
    hits += viewer.matched == n;
  }
  std::cout << "Decoded " << viewer.decoded << " frames, matched " << hits << "/" << changes << " markers\n";
  if (!host.backend || !viewer.backend || host.failed || viewer.failed || viewer.decoded < 120) return 2;
  // Allow a few missed deadlines during startup and resizing.
  return hits >= changes - 4 ? 0 : 1;
}
