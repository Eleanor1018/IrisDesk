#if defined(__linux__) && !defined(__ANDROID__)
#include "portal_linux.hpp"

#include <libyuv.h>
#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>

#include <cerrno>
#include <thread>
#include <vector>

namespace iris::linux_capture {
namespace {
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;

// Use mapped CPU buffers only. PipeWire owns the source until queue_buffer.
// The owned output retains the latest frame even when the compositor idles.
struct Pixels {
  spa_video_info_raw info{};
  std::vector<uint8_t> bytes;
  bool pending = false;

  int width() const { return info.size.width & ~1u; }
  int height() const { return info.size.height & ~1u; }

  bool configure(const spa_pod *format) {
    spa_video_info_raw next{};
    uint32_t type = 0, subtype = 0;
    if (!format || spa_format_parse(format, &type, &subtype) < 0 ||
        type != SPA_MEDIA_TYPE_video || subtype != SPA_MEDIA_SUBTYPE_raw ||
        spa_format_video_raw_parse(format, &next) < 0 ||
        (next.flags & SPA_VIDEO_FLAG_MODIFIER))
      return false;
    if (next.format != SPA_VIDEO_FORMAT_BGRx && next.format != SPA_VIDEO_FORMAT_BGRA &&
        next.format != SPA_VIDEO_FORMAT_RGBx && next.format != SPA_VIDEO_FORMAT_RGBA)
      return false;
    auto [w, h] = next.size;
    if (w < 2 || h < 2 || w > 16384 || h > 16384 || w * h > 40000000)
      return false;
    if (info.size.width && (info.size.width != w || info.size.height != h ||
                            info.format != next.format))
      return false;
    info = next;
    bytes.resize(width() * height() * 3 / 2);
    return true;
  }

  bool copy(spa_buffer *buffer) {
    if (!buffer || buffer->n_datas != 1 || !buffer->datas ||
        (buffer->n_metas && !buffer->metas) || bytes.empty())
      return false;
    const auto &plane = buffer->datas[0];
    if (!plane.chunk || !plane.data ||
        (plane.type != SPA_DATA_MemFd && plane.type != SPA_DATA_MemPtr))
      return false;
    const auto &chunk = *plane.chunk;
    if (!chunk.size || (chunk.flags & SPA_CHUNK_FLAG_CORRUPTED))
      return true;
    if ((chunk.flags & SPA_CHUNK_FLAG_EMPTY) || chunk.stride < width() * 4 ||
        chunk.stride > (1 << 20) || chunk.offset >= plane.maxsize ||
        chunk.size > plane.maxsize - chunk.offset || chunk.size > INT32_MAX ||
        uint64_t(chunk.stride) * (height() - 1) + width() * 4 > chunk.size)
      return false;
    // Never expose pixels outside a compositor crop. A changed layout or
    // unsupported transformation requires a new share.
    for (uint32_t i = 0; i < buffer->n_metas; ++i) {
      const auto &m = buffer->metas[i];
      if (m.type == SPA_META_VideoCrop) {
        if (!m.data || m.size < sizeof(spa_meta_region))
          return false;
        const auto *crop = static_cast<const spa_meta_region *>(m.data);
        const auto &region = crop->region;
        if (spa_meta_region_is_valid(crop) &&
            (region.position.x || region.position.y ||
             region.size.width != info.size.width || region.size.height != info.size.height))
          return false;
      } else if (m.type == SPA_META_VideoTransform) {
        if (!m.data || m.size < sizeof(spa_meta_videotransform) ||
            static_cast<const spa_meta_videotransform *>(m.data)->transform !=
                SPA_META_TRANSFORMATION_None)
          return false;
      } else if (m.type == SPA_META_Header) {
        if (!m.data || m.size < sizeof(spa_meta_header))
          return false;
        const auto flags = static_cast<const spa_meta_header *>(m.data)->flags;
        if (flags & (SPA_META_HEADER_FLAG_CORRUPTED | SPA_META_HEADER_FLAG_GAP))
          return true;
      }
    }
    const bool bgra = info.format == SPA_VIDEO_FORMAT_BGRA ||
                      info.format == SPA_VIDEO_FORMAT_BGRx;
    auto convert = bgra ? libyuv::ARGBToNV12 : libyuv::ABGRToNV12;
    auto *source = static_cast<const uint8_t *>(plane.data) + chunk.offset;
    auto *y = bytes.data();
    if (convert(source, chunk.stride, y, width(), y + width() * height(),
                width(), width(), height()) != 0)
      return false;
    pending = true;
    return true;
  }
};

// No RT_PROCESS flag. Stream callbacks, portal events and the application's
// frame callback are serialized on the same worker thread.
class Stream {
  pw_loop *loop_ = nullptr;
  pw_context *context_ = nullptr;
  pw_core *core_ = nullptr;
  pw_stream *stream_ = nullptr;
  pw_stream_events events_{};
  pw_core_events core_events_{};
  spa_hook stream_hook_{}, core_hook_{};
  bool failed_ = false;

  void set_format(const spa_pod *format) {
    if (!pixels.configure(format)) {
      failed_ = true;
      return;
    }
    alignas(8) uint8_t data[256];
    spa_pod_builder builder;
    spa_pod_builder_init(&builder, data, sizeof(data));
    const int types = (1 << SPA_DATA_MemFd) | (1 << SPA_DATA_MemPtr);
    const auto *buffers = static_cast<const spa_pod *>(spa_pod_builder_add_object(
        &builder, SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(1),
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(types)));
    if (!buffers || pw_stream_update_params(stream_, &buffers, 1) < 0)
      failed_ = true;
  }

  void process() {
    pw_buffer *newest = nullptr;
    while (auto *buffer = pw_stream_dequeue_buffer(stream_)) {
      if (newest && pw_stream_queue_buffer(stream_, newest) < 0)
        failed_ = true;
      newest = buffer;
    }
    if (newest) {
      if (!failed_ && !pixels.copy(newest->buffer))
        failed_ = true;
      if (pw_stream_queue_buffer(stream_, newest) < 0)
        failed_ = true;
    }
  }

public:
  Pixels pixels;

  Stream() { pw_init(nullptr, nullptr); }
  ~Stream() {
    if (stream_)
      pw_stream_destroy(stream_);
    if (core_)
      pw_core_disconnect(core_);
    if (context_)
      pw_context_destroy(context_);
    if (loop_) {
      pw_loop_leave(loop_);
      pw_loop_destroy(loop_);
    }
    pw_deinit();
  }

  bool open(Portal &portal, int fps) {
    loop_ = pw_loop_new(nullptr);
    if (!loop_)
      return false;
    pw_loop_enter(loop_);
    context_ = pw_context_new(loop_, nullptr, 0);
    if (!context_)
      return false;
    const int fd = portal.open_remote();
    if (fd < 0)
      return false;
    core_ = pw_context_connect_fd(context_, fd, nullptr, 0);
    if (!core_)
      return false;
    core_events_.version = PW_VERSION_CORE_EVENTS;
    core_events_.error = [](void *p, uint32_t, int, int, const char *) {
      static_cast<Stream *>(p)->failed_ = true;
    };
    if (pw_core_add_listener(core_, &core_hook_, &core_events_, this) < 0)
      return false;

    const auto serial = std::to_string(portal.serial);
    auto *props = pw_properties_new(PW_KEY_MEDIA_TYPE, "Video", PW_KEY_MEDIA_CATEGORY,
                                    "Capture", PW_KEY_MEDIA_ROLE, "Screen", nullptr);
    if (!props)
      return false;
    // Newer portals provide a non-reusable serial. Older ones provide only
    // a node id scoped to their restricted PipeWire remote.
    if (portal.serial && pw_properties_set(props, PW_KEY_TARGET_OBJECT, serial.c_str()) < 0) {
      pw_properties_free(props);
      return false;
    }
    stream_ = pw_stream_new(core_, "IrisDesk", props);
    if (!stream_)
      return false;
    events_.version = PW_VERSION_STREAM_EVENTS;
    events_.state_changed = [](void *p, pw_stream_state old, pw_stream_state state,
                               const char *) {
      if (state == PW_STREAM_STATE_ERROR || state == PW_STREAM_STATE_UNCONNECTED ||
          (old == PW_STREAM_STATE_STREAMING && state == PW_STREAM_STATE_PAUSED))
        static_cast<Stream *>(p)->failed_ = true;
    };
    events_.param_changed = [](void *p, uint32_t id, const spa_pod *format) {
      if (id != SPA_PARAM_Format)
        return;
      auto &self = *static_cast<Stream *>(p);
      try {
        self.set_format(format);
      } catch (...) {
        self.failed_ = true;
      }
    };
    events_.process = [](void *p) { static_cast<Stream *>(p)->process(); };
    pw_stream_add_listener(stream_, &stream_hook_, &events_, this);

    alignas(8) uint8_t data[1024];
    spa_pod_builder builder;
    spa_pod_builder_init(&builder, data, sizeof(data));
    spa_rectangle preferred{1920, 1080}, minimum{2, 2}, maximum{16384, 16384};
    spa_fraction rate{static_cast<uint32_t>(fps), 1}, slow{0, 1}, fast{360, 1};
    const auto *params = static_cast<const spa_pod *>(spa_pod_builder_add_object(
        &builder, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat,
        SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
        SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
        SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(5, SPA_VIDEO_FORMAT_BGRx,
            SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA, SPA_VIDEO_FORMAT_RGBx,
            SPA_VIDEO_FORMAT_RGBA),
        SPA_FORMAT_VIDEO_size, SPA_POD_CHOICE_RANGE_Rectangle(&preferred, &minimum, &maximum),
        SPA_FORMAT_VIDEO_framerate, SPA_POD_CHOICE_RANGE_Fraction(&rate, &slow, &fast)));
    auto flags = static_cast<pw_stream_flags>(PW_STREAM_FLAG_AUTOCONNECT |
                                             PW_STREAM_FLAG_MAP_BUFFERS |
                                             PW_STREAM_FLAG_DONT_RECONNECT);
    return params && pw_stream_connect(stream_, PW_DIRECTION_INPUT,
                                        portal.serial ? PW_ID_ANY : portal.node,
                                        flags, &params, 1) >= 0;
  }

  bool iterate() {
    int result = pw_loop_iterate(loop_, 10);
    return !failed_ && (result >= 0 || result == -EINTR);
  }
};

class Wayland final : public Capture {
  std::atomic<bool> stopping_{false};
  std::atomic<int> status_{0};
  std::thread worker_;

  void run(int fps, Callback frame, void *user) {
    Session desktop;
    Portal portal(stopping_, desktop);
    if (stopping_ || !desktop.open("wayland") || !portal.select_monitor())
      return;
    Stream stream;
    if (!stream.open(portal, fps))
      return;
    auto next = Clock::now();
    auto check = next;
    const auto period = std::chrono::nanoseconds(1000000000 / fps);
    auto &pixels = stream.pixels;
    while (!stopping_ && portal.active() && stream.iterate()) {
      auto now = Clock::now();
      const bool publish = pixels.pending && now >= next;
      if (publish || now >= check) {
        if (!desktop.unlocked() || !portal.active())
          return;
        check = now + 100ms;
      }
      if (publish && !stopping_) {
        frame(user, pixels.bytes.data(), pixels.width(), pixels.height());
        pixels.pending = false;
        next = now + period;
      }
    }
  }

public:
  Wayland(int fps, Callback frame, void *user)
      : worker_([this, fps, frame, user] {
          try {
            run(fps, frame, user);
          } catch (...) {
            // Never unwind through a native callback or a worker entry point.
          }
          if (!stopping_)
            status_ = -1;
        }) {}

  ~Wayland() override {
    stopping_ = true;
    worker_.join();
  }

  int status() const override { return status_.load(); }
};
} // namespace

std::unique_ptr<Capture> start_wayland(int fps, Callback frame, void *user) {
  return std::make_unique<Wayland>(fps, frame, user);
}
} // namespace iris::linux_capture
#endif
