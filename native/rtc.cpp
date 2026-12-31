// A deliberately small C ABI. Neither Rust nor the webview sees MiniRTC
// structs.
#include "text_path.hpp"
#include <algorithm>
#include <cstring>
#include <minirtc.h>
#include <new>
#include <string_view>

#if defined(IRIS_DESKTOP) && (defined(__APPLE__) || defined(_WIN32))
#include "capture.h"
#include "native_video_frame.h"
#endif

namespace {
struct Peer {
  void *user;
  int (*notify)(void *, int, int, const char *, size_t, const char *, size_t,
                int, int);
  MiniRtcOnSignalExchange exchange;
  MiniRtcPeerPtr *rtc = nullptr;
  bool direct = false;

  int emit(int kind, int code, const char *id = nullptr, size_t len = 0,
           const char *data = nullptr, size_t size = 0, int w = 0, int h = 0) {
    return notify(user, kind, code, id, len, data, size, w, h);
  }
  ~Peer() {
    if (rtc && direct)
      MiniRtcCloseDirectSession(rtc);
    if (rtc)
      MiniRtcDestroyPeer(&rtc);
  }
};
Peer &peer(void *p) { return *static_cast<Peer *>(p); }

void video(const MiniRtcVideoFrame *frame, const char *id, size_t len,
           const char *, size_t, void *p) {
  if (frame && frame->data && frame->width <= 16384 && frame->height <= 16384)
    peer(p).emit(1, 0, id, len, frame->data, frame->size,
                 static_cast<int>(frame->width),
                 static_cast<int>(frame->height));
}
void data(const char *bytes, size_t size, const char *id, size_t len,
          const char *stream, size_t n, void *p) {
  if (!stream)
    return;
  const std::string_view name(stream, n);
  if (name == "control" || name == "cursor" || name == "file") {
    const int lane = name == "file" ? 2 : (name == "cursor" ? 1 : 0);
    peer(p).emit(2, lane, id, len, bytes, size);
  }
}
// Stats callback h: bit 0 is SRTP. Only attach a route to an authenticated
// sample so older clients treating h as a bool cannot mistake it for SRTP.
// Never pass endpoint addresses or ICE credentials through the callback.
int media_path(MiniRtcTraversalMode mode, const MiniRtcNetTrafficStats &s) {
  if (!s.srtp_active)
    return 0;
  if (mode == MiniRtcTraversalRelay) {
    const std::string_view protocol(s.relay_protocol,
                                    strnlen(s.relay_protocol, sizeof(s.relay_protocol)));
    if (protocol == "UDP")
      return 7;
    if (protocol == "TCP")
      return 9;
    if (protocol == "TLS")
      return 11;
    return 1; // The other peer may be the only one relaying.
  }
  // MiniRTC formats direct endpoints as IPv4:port or [IPv6]:port.
  if (s.local_endpoint[0] && s.remote_endpoint[0]) {
    if (s.local_endpoint[0] == '[' && s.remote_endpoint[0] == '[')
      return 5;
    if (s.local_endpoint[0] != '[' && s.remote_endpoint[0] != '[')
      return 3;
  }
  return 1;
}
void stats(const char *, size_t, MiniRtcTraversalMode mode,
           const MiniRtcNetTrafficStats *s, const char *id, size_t n, void *p) {
  // The local id from the login report may contain credentials.
  if (!s || !id || !n || mode == MiniRtcTraversalUnknown)
    return;
  const char *backend =
      s->video_encoder[0] ? s->video_encoder : s->video_decoder;
  const size_t length = strnlen(backend, 128);
  const int rtt = static_cast<int>(std::clamp(s->rtt_ms, -1.0, 60000.0));
  // Older libraries expose only control and cursor. Advertise the file
  // stream only after the secure-ready callback.
  const int flags = media_path(mode, *s) | (s->srtp_active ? 0x10 : 0) |
                    (iris::text_path_ready(*s) ? 0x20 : 0);
#if defined(IRIS_DESKTOP)
  if (s->srtp_active && (s->video_timing.encode.samples || s->video_timing.decode.samples)) {
    // One event per stats report, never one per frame. Rust consumes a
    // fixed prefix of 12 native-endian u64s followed by the backend name.
    static_assert(sizeof(MiniRtcVideoTiming) == 12 * sizeof(uint64_t));
    char report[sizeof(MiniRtcVideoTiming) + 128];
    memcpy(report, &s->video_timing, sizeof(MiniRtcVideoTiming));
    memcpy(report + sizeof(MiniRtcVideoTiming), backend, length);
    peer(p).emit(9, mode, id, n, report, sizeof(MiniRtcVideoTiming) + length, rtt, flags);
    return;
  }
#endif
  peer(p).emit(3, mode, id, n, backend, length, rtt, flags);
}
} // namespace

extern "C" {
Peer *iris_create(void *user, decltype(Peer::notify) notify,
                  MiniRtcOnSignalExchange exchange, const char *server,
                  const char *login, int hardware, int text, int relay) {
  if (!user || !notify || !server || strlen(server) >= 256)
    return nullptr;
  auto *p = new (std::nothrow) Peer{user, notify, exchange};
  if (!p)
    return nullptr;
  MiniRtcConfigureLogging(MiniRtcLogOff, nullptr, nullptr);
  MiniRtcParams c{};
  c.user_data = p;
  c.user_id = login;
  memcpy(c.signal_server_ip, server, strlen(server) + 1);
  c.signal_server_port = 443;
  c.hardware_acceleration = hardware != 0;
  c.enable_srtp = true;
  c.turn_mode = !*server
                    ? MiniRtcTurnDisabled
                    : (relay ? MiniRtcTurnForceUdpTcp : MiniRtcTurnAutoUdpTcp);
  c.video_content_type = MiniRtcVideoContentTypeScreenContent;
  c.video_quality = MiniRtcVideoQualityHigh;
  c.video_frame_rate = text ? 30 : 60;
  c.direct_start_bitrate_bps = 8000000;
  c.relay_start_bitrate_bps = 4000000;
  c.video_degradation_preference =
      text ? MiniRtcVideoDegradationPreferenceMaintainResolution
           : MiniRtcVideoDegradationPreferenceMaintainFrameRate;
  c.disable_receiver_padding_probing = true;
  c.on_receive_data_buffer = data;
  c.on_receive_video_frame = video;
  c.on_net_status_report = stats;
  c.on_connection_status = [](MiniRtcConnectionStatus s, const char *id,
                              size_t n, void *p) { peer(p).emit(4, s, id, n); };
  c.on_signal_status = [](MiniRtcSignalStatus s, const char *id, size_t n,
                          void *p) { peer(p).emit(5, s, id, n); };
  c.on_signal_message = [](const char *msg, size_t size, void *p) {
    peer(p).emit(6, 0, nullptr, 0, msg, size);
  };
  if (exchange)
    c.on_signal_exchange = [](int stage, const char *msg, size_t len,
                              char *reply, size_t space, void *p) {
      return peer(p).exchange(stage, msg, len, reply, space, peer(p).user);
    };
  p->rtc =
      MiniRtcCreatePeerWithVideoCodec(&c, nullptr, MiniRtcVideoCodecH264Only);
  if (!p->rtc || MiniRtcAddVideoStream(p->rtc, "desktop") ||
      MiniRtcAddDataStream(p->rtc, "control", true) ||
      MiniRtcAddDataStream(p->rtc, "file", true) ||
      MiniRtcAddDataStream(p->rtc, "cursor", false)) {
    delete p;
    return nullptr;
  }
  return p;
}
void iris_destroy(Peer *p) { delete p; }
int iris_direct(Peer *p, const char *session, const char *local,
                const char *remote, int offer) {
  MiniRtcDirectOptions o{};
  o.struct_size = sizeof(o);
  o.version = 1;
  o.local_id = offer ? "viewer" : "host";
  o.remote_id = offer ? "host" : "viewer";
  o.session_id = session;
  o.local_address = local;
  o.remote_address = remote;
  o.offerer = offer != 0;
  o.context = p;
  o.send_signal = [](const char *msg, size_t n, void *p) {
    return peer(p).emit(7, 0, nullptr, 0, msg, n);
  };
  o.on_error = [](MiniRtcDirectError e, void *p) { peer(p).emit(8, e); };
  if (MiniRtcInitDirectPeer(p->rtc, &o))
    return -1;
  p->direct = true;
  return MiniRtcStartDirectSession(p->rtc, o.offerer);
}
int iris_resume(Peer *p) { return MiniRtcResumeSignal(p->rtc); }
int iris_login(Peer *p) { return MiniRtcInit(p->rtc); }
int iris_join(Peer *p, const char *target) {
  return MiniRtcJoinConnection(p->rtc, target);
}
int iris_signal(Peer *p, const char *msg, size_t n) {
  return p->direct ? MiniRtcReceiveDirectSignal(p->rtc, msg, n)
                   : MiniRtcSendSignalMessage(p->rtc, msg, n);
}
int iris_minimums(Peer *p, const char *id, size_t n) {
  // A pixel floor also constrains IDR retries. Dense desktops may never fit
  // the initial or recovery budget at 1080p. Prefer detail over cadence while
  // leaving MiniRTC free to resize a keyframe on a constrained path.
  return MiniRtcUpdateVideoMinimums(p->rtc, id, n, 0,
                                    MiniRtcVideoQualityFloorHigh);
}
int iris_reset_video(Peer *p, const char *id, size_t n) {
  // MiniRTC invalidates queued encodes synchronously and posts ordered pacer
  // cleanup before the resume keyframe. Neither audio nor data is paused.
  const int paused = MiniRtcSetVideoSendPaused(p->rtc, id, n, true);
  if (paused != 0)
    return paused;
  return MiniRtcSetVideoSendPaused(p->rtc, id, n, false);
}
int iris_frame(Peer *p, const char *id, size_t n, const char *bytes,
               size_t size, int w, int h) {
  MiniRtcVideoFrame f{};
  f.data = bytes;
  f.size = size;
  f.width = w;
  f.height = h;
  return MiniRtcSendVideoFrameToPeer(p->rtc, &f, "desktop", id, n);
}
#if defined(IRIS_DESKTOP) && (defined(__APPLE__) || defined(_WIN32))
void *iris_frame_retain(const void *descriptor, int width, int height) {
  const auto *frame = minirtc::GetNativeVideoFrame(
      static_cast<const MiniRtcNativeVideoFrame *>(descriptor));
  if (!frame || width <= 0 || height <= 0 ||
      frame->width != static_cast<unsigned>(width) ||
      frame->height != static_cast<unsigned>(height))
    return nullptr;
  return new (std::nothrow) minirtc::NativeVideoFrameRef(frame);
}
void iris_frame_release(void *handle) {
  delete static_cast<minirtc::NativeVideoFrameRef *>(handle);
}
int iris_frame_copy_nv12(const void *handle, unsigned char *dst, size_t size,
                         int width, int height) {
  const auto *ref = static_cast<const minirtc::NativeVideoFrameRef *>(handle);
  const auto *frame = ref ? ref->Get() : nullptr;
  size_t required = 0;
  if (!frame || !dst || width <= 0 || height <= 0 ||
      frame->width != static_cast<unsigned>(width) ||
      frame->height != static_cast<unsigned>(height) ||
      !minirtc::GetNv12FrameSize(frame->width, frame->height, &required) ||
      size != required)
    return -1;
  return frame->copy_to_nv12(frame->owner, dst, size);
}
int iris_native_frame(Peer *p, const char *id, size_t n, const void *handle) {
  const auto *ref = static_cast<const minirtc::NativeVideoFrameRef *>(handle);
  if (!ref || !ref->Get())
    return -1;
  MiniRtcVideoFrame f{};
  f.native_frame = ref->Get();
  f.width = f.native_frame->width;
  f.height = f.native_frame->height;
  if (!minirtc::GetNv12FrameSize(f.width, f.height, &f.size))
    return -1;
  // The queue takes its own reference. Leave the timestamp unset so retries
  // of the same surface get a fresh presentation timestamp each time.
  return MiniRtcSendVideoFrameToPeer(p->rtc, &f, "desktop", id, n);
}
#endif
int iris_send(Peer *p, const char *id, size_t n, const char *msg, size_t size,
              int lane) {
  if (lane == 1)
    return MiniRtcSendDataFrameToPeer(p->rtc, msg, size, "cursor", id, n);
  if (lane != 0 && lane != 2)
    return -1;
  // MiniRTC paces the reliable "file" KCP stream independently of control.
  const char *stream = lane == 2 ? "file" : "control";
  return MiniRtcSendReliableDataFrameToPeer(p->rtc, msg, size, stream, id, n);
}
}
