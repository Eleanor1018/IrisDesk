#if defined(__linux__) && !defined(__ANDROID__)
// X11 RandR monitor capture. XCB exposes GetImage protocol errors to this session
// without installing process-wide Xlib handlers or exiting on disconnect.
// Link libxcb, libxcb-randr, libsystemd (sd-bus), libyuv, libdl and pthread.
// XFixes needs the XCB headers at build time. The library is optional.
#include "capture.h"
#include "capture_linux.hpp"
#include "cursor.hpp"
#include "display_identity.hpp"
#include "portal_input_linux.hpp"

#include <dlfcn.h>
#include <libyuv.h>
#include <poll.h>
#include <systemd/sd-bus.h>
#include <xcb/randr.h>
#include <xcb/xcb.h>
#include <xcb/xcbext.h>
#include <xcb/xfixes.h>

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstdlib>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

namespace iris::linux_capture {
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;
template <class T> using Owned = std::unique_ptr<T, decltype(&std::free)>;

constexpr auto kLogin = "org.freedesktop.login1";
constexpr auto kSession = "org.freedesktop.login1.Session";

bool Session::property(const char *name, bool expected) const {
  int value = 0;
  return sd_bus_get_property_trivial(bus_.get(), kLogin, path_.c_str(),
                                     kSession, name, nullptr,
                                     SD_BUS_TYPE_BOOLEAN, &value) >= 0 &&
         (value != 0) == expected;
}

std::optional<std::string> Session::text(const char *name) const {
  char *value = nullptr;
  if (sd_bus_get_property_string(bus_.get(), kLogin, path_.c_str(), kSession,
                                 name, nullptr, &value) < 0)
    return {};
  Owned<char> result(value, std::free);
  return result.get();
}

bool Session::open(std::string_view kind, std::string_view display) {
  sd_bus *connection = nullptr;
  if (sd_bus_open_system(&connection) < 0)
    return false;
  bus_.reset(connection);
  if (sd_bus_set_method_call_timeout(connection, 150000) < 0)
    return false;

  auto id = text("Id");
  char *encoded = nullptr;
  if (!id || id->empty() ||
      sd_bus_path_encode("/org/freedesktop/login1/session", id->c_str(),
                         &encoded) < 0)
    return false;
  Owned<char> path(encoded, std::free);
  path_ = path.get();
  if (text("Type") != kind || !property("Remote", false))
    return false;
  if (kind == "x11") {
    // A single X display can have multiple numbered root screens.
    auto reported = text("Display");
    if (!reported || (!reported->empty() &&
        reported->substr(0, reported->find('.')) != display.substr(0, display.find('.'))))
      return false;
  }
  return unlocked();
}

bool Session::unlocked() const {
  return property("Active", true) && property("LockedHint", false);
}

// GetImage in ZPixmap format uses the server's native pixel packing. Accept
// little-endian 0x00RRGGBB or 0xAARRGGBB only (libyuv ARGB in memory).
bool compatible(const xcb_setup_t *setup, const xcb_screen_t *screen) {
  if (setup->image_byte_order != XCB_IMAGE_ORDER_LSB_FIRST ||
      (screen->root_depth != 24 && screen->root_depth != 32))
    return false;
  bool packed = false;
  for (auto f = xcb_setup_pixmap_formats_iterator(setup); f.rem; xcb_format_next(&f)) {
    if (f.data->depth == screen->root_depth)
      packed = f.data->bits_per_pixel == 32 && f.data->scanline_pad <= 32;
  }
  for (auto d = xcb_screen_allowed_depths_iterator(screen); d.rem; xcb_depth_next(&d)) {
    if (d.data->depth != screen->root_depth)
      continue;
    for (auto v = xcb_depth_visuals_iterator(d.data); v.rem; xcb_visualtype_next(&v)) {
      const auto &visual = *v.data;
      if (visual.visual_id == screen->root_visual)
        return packed && visual._class == XCB_VISUAL_CLASS_TRUE_COLOR &&
               visual.red_mask == 0xff0000 && visual.green_mask == 0xff00 &&
               visual.blue_mask == 0xff;
    }
  }
  return false;
}

class X11 final : public Capture {
  Session session_;
  struct CloseModule {
    void operator()(void *handle) const { dlclose(handle); }
  };
  std::unique_ptr<void, CloseModule> xfixes_;
  decltype(&xcb_xfixes_get_cursor_image) cursor_ = nullptr;
  std::unique_ptr<xcb_connection_t, decltype(&xcb_disconnect)> connection_{
      nullptr, xcb_disconnect};
  xcb_screen_t root_{};
  bool randr_ = false;
  IrisDisplay selected_{};
  int width_ = 0, height_ = 0;
  std::vector<uint8_t> nv12_;
  std::atomic<bool> stopping_{false};
  std::atomic<int> status_{0};
  std::mutex mutex_;
  std::condition_variable wake_;
  std::thread worker_;

  // Keep stop responsive even when the X server stops answering requests.
  template <class Reply>
  Owned<Reply> receive(unsigned sequence, Clock::time_point deadline) {
    auto *c = connection_.get();
    pollfd fd{xcb_get_file_descriptor(c), POLLIN, 0};
    while (!stopping_ && !xcb_connection_has_error(c) && Clock::now() < deadline) {
      void *bytes = nullptr;
      xcb_generic_error_t *error = nullptr;
      if (xcb_poll_for_reply(c, sequence, &bytes, &error)) {
        Owned<Reply> reply(static_cast<Reply *>(bytes), std::free);
        if (error) {
          std::free(error);
          break;
        }
        return reply;
      }
      int result = poll(&fd, 1, 15);
      if ((result < 0 && errno != EINTR) ||
          (result > 0 && (fd.revents & (POLLERR | POLLHUP | POLLNVAL))))
        break;
    }
    return {nullptr, std::free};
  }

  // RandR 1.5 maps active logical monitors to rectangles within this root,
  // including mirrored outputs. Older X servers expose the root as one screen.
  bool probe_monitors() {
    auto *c = connection_.get();
    const auto deadline = Clock::now() + 750ms;
    xcb_prefetch_extension_data(c, &xcb_randr_id);
    const auto sync = xcb_get_geometry(c, root_.root);
    if (xcb_flush(c) <= 0 || !receive<xcb_get_geometry_reply_t>(sync.sequence, deadline))
      return false;
    const auto *ext = xcb_get_extension_data(c, &xcb_randr_id);
    if (!ext)
      return false;
    if (!ext->present)
      return true;
    auto query = xcb_randr_query_version(c, 1, 5);
    if (xcb_flush(c) <= 0)
      return false;
    auto version = receive<xcb_randr_query_version_reply_t>(query.sequence, deadline);
    if (!version)
      return false;
    randr_ = version->major_version > 1 ||
             (version->major_version == 1 && version->minor_version >= 5);
    return true;
  }

  int monitors(unsigned sequence, Clock::time_point deadline, IrisDisplay *out, int capacity) {
    if (!randr_) {
      const int w = root_.width_in_pixels, h = root_.height_in_pixels;
      out[0] = {UINT64_MAX, 0, 0, w, h, w, h, 1};
      return 1;
    }
    auto reply = receive<xcb_randr_get_monitors_reply_t>(sequence, deadline);
    if (!reply || reply->nMonitors > 32)
      return 0;

    int used = 0;
    size_t remaining = size_t(reply->length) * 4;
    for (auto it = xcb_randr_get_monitors_monitors_iterator(reply.get());
         it.rem && used < capacity; xcb_randr_monitor_info_next(&it)) {
      if (remaining < sizeof(*it.data))
        return 0;
      const auto &m = *it.data;
      const size_t length = sizeof(m) + size_t(m.nOutput) * sizeof(xcb_randr_output_t);
      if (remaining < length)
        return 0;
      remaining -= length;
      if (!m.name || m.x < 0 || m.y < 0 || m.width < 2 || m.height < 2 ||
          m.x + m.width > root_.width_in_pixels || m.y + m.height > root_.height_in_pixels)
        continue;
      // A RandR name alone can be reused for another set of outputs. Keep
      // the login session, root and backing outputs pinned across mode changes.
      iris::display::Identity source;
      source.append(session_.path().data(), session_.path().size());
      source.add(root_.root);
      source.add(m.name);
      source.append(it.data + 1, size_t(m.nOutput) * sizeof(xcb_randr_output_t));
      out[used++] = {source.id(), m.x, m.y, m.width, m.height, m.width, m.height, m.primary};
    }
    return used;
  }

  void enable_cursor() {
    // Optional at runtime, both on the client and on the X server. Sending an
    // XCB extension request before checking support can close the connection.
    xfixes_.reset(dlopen("libxcb-xfixes.so.0", RTLD_NOW | RTLD_LOCAL));
    if (!xfixes_)
      return;
    auto *id = static_cast<xcb_extension_t *>(dlsym(xfixes_.get(), "xcb_xfixes_id"));
    auto query = reinterpret_cast<decltype(&xcb_xfixes_query_version)>(
        dlsym(xfixes_.get(), "xcb_xfixes_query_version"));
    if (!id || !query)
      return;
    auto *c = connection_.get();
    const auto deadline = Clock::now() + 750ms;
    // Poll for a later reply so get_extension_data only reads cached data.
    xcb_prefetch_extension_data(c, id);
    auto sync = xcb_get_geometry(c, root_.root);
    if (xcb_flush(c) <= 0 || !receive<xcb_get_geometry_reply_t>(sync.sequence, deadline))
      return;
    const auto *ext = xcb_get_extension_data(c, id);
    if (!ext || !ext->present)
      return;
    auto version = query(c, 1, 0);
    if (xcb_flush(c) <= 0)
      return;
    auto reply = receive<xcb_xfixes_query_version_reply_t>(version.sequence, deadline);
    if (reply && reply->major_version >= 1)
      cursor_ = reinterpret_cast<decltype(cursor_)>(
          dlsym(xfixes_.get(), "xcb_xfixes_get_cursor_image"));
  }

  bool layout_changed() {
    // Pre-RandR servers expose the whole root. Never silently broaden the
    // authorized area by reopening a differently sized desktop there.
    if (randr_ && session_.unlocked())
      status_ = IRIS_CAPTURE_LAYOUT_CHANGED;
    return false;
  }

  bool read_frame() {
    if (!session_.unlocked() || stopping_)
      return false;
    auto *c = connection_.get();
    auto image = xcb_get_image(c, XCB_IMAGE_FORMAT_Z_PIXMAP, root_.root,
                               selected_.x, selected_.y, width_, height_, UINT32_MAX);
    // Even when root geometry is unchanged an output may have moved. Verify
    // the selected region in this batch before releasing any pixels.
    const auto layout = randr_ ? xcb_randr_get_monitors(c, root_.root, 1).sequence : 0;
    // Ask in the same batch as the desktop image. XFixes reports a global
    // cursor, so on multi-root servers also verify it belongs to this root.
    const auto pointer = cursor_ ? cursor_(c).sequence : 0;
    const auto screen = pointer && xcb_get_setup(c)->roots_len > 1
        ? xcb_query_pointer(c, root_.root).sequence : 0;
    auto geometry = xcb_get_geometry(c, root_.root);
    if (xcb_flush(c) <= 0)
      return false;
    const auto deadline = Clock::now() + 750ms;
    auto pixels = receive<xcb_get_image_reply_t>(image.sequence, deadline);
    // A shrinking root can make the old GetImage rectangle invalid. Check
    // the matching geometry reply before treating that as a protocol error.
    auto size = receive<xcb_get_geometry_reply_t>(geometry.sequence, deadline);
    if (!size || size->depth != root_.root_depth)
      return false;
    if (size->width != root_.width_in_pixels || size->height != root_.height_in_pixels)
      return layout_changed();
    if (randr_) {
      IrisDisplay current[32];
      const int count = monitors(layout, deadline, current, 32);
      if (std::none_of(current, current + count, [this](const IrisDisplay &d) {
            return d.id == selected_.id && d.primary == selected_.primary &&
                   d.x == selected_.x && d.y == selected_.y &&
                   d.width == selected_.width && d.height == selected_.height;
          }))
        return count > 0 ? layout_changed() : false;
    }
    if (!pixels || pixels->depth != root_.root_depth ||
        pixels->visual != root_.root_visual ||
        pixels->length != static_cast<uint32_t>(width_ * height_))
      return false;
    auto *bgra = xcb_get_image_data(pixels.get());
    if (pointer) {
      auto shape = receive<xcb_xfixes_get_cursor_image_reply_t>(pointer, deadline);
      if (screen) {
        auto location = receive<xcb_query_pointer_reply_t>(screen, deadline);
        if (!location || !location->same_screen)
          shape.reset();
      }
      // XFixes v1 GetCursorImage appends a premultiplied ARGB array.
      // https://www.x.org/releases/current/doc/fixesproto/fixesproto.txt
      if (shape && shape->length == uint32_t(shape->width) * shape->height) {
        const auto *data = reinterpret_cast<const uint8_t *>(shape.get() + 1);
        const cursor::Shape sprite{cursor::Format::Premultiplied, shape->width, shape->height,
                                   shape->width * 4u, data, size_t(shape->length) * 4};
        sprite.draw(bgra, width_, height_, width_ * 4,
                    shape->x - shape->xhot - selected_.x, shape->y - shape->yhot - selected_.y);
      }
    }
    auto *y = nv12_.data();
    auto *uv = y + width_ * height_;
    return libyuv::ARGBToNV12(bgra, width_ * 4,
                              y, width_, uv, width_, width_, height_) == 0 &&
           !xcb_connection_has_error(c) && session_.unlocked();
  }

  void run(int fps, Callback frame, void *user) noexcept {
    try {
      enable_cursor();
      const auto period = std::chrono::nanoseconds(1000000000 / fps);
      while (!stopping_) {
        const auto start = Clock::now();
        if (!read_frame()) {
          if (!stopping_ && !status_.load())
            status_ = -1;
          return;
        }
        if (stopping_)
          return;
        frame(user, nv12_.data(), width_, height_);
        timing.record(start);
        std::unique_lock<std::mutex> lock(mutex_);
        wake_.wait_until(lock, start + period, [this] { return stopping_.load(); });
      }
    } catch (...) {
      status_ = -1;
    }
  }

public:
  int list(IrisDisplay *out, int capacity) {
    const char *display = std::getenv("DISPLAY");
    if (!display || display[0] != ':' || !session_.open("x11", display))
      return -1;

    int index = 0;
    connection_.reset(xcb_connect(display, &index));
    auto *c = connection_.get();
    if (!c || xcb_connection_has_error(c) || index < 0)
      return 0;
    const auto *setup = xcb_get_setup(c);
    auto screens = xcb_setup_roots_iterator(setup);
    while (screens.rem && index-- > 0)
      xcb_screen_next(&screens);
    if (!screens.rem || !compatible(setup, screens.data))
      return 0;
    root_ = *screens.data;
    if (!probe_monitors())
      return 0;
    const auto layout = randr_ ? xcb_randr_get_monitors(c, root_.root, 1).sequence : 0;
    if (randr_ && xcb_flush(c) <= 0)
      return 0;
    return monitors(layout, Clock::now() + 750ms, out, capacity);
  }

  bool start(int fps, Callback frame, void *user, uint64_t requested, IrisDisplay &selected) {
    IrisDisplay displays[32];
    const int count = list(displays, 32);
    if (count < 0) {
      selected.primary = -1;
      return false;
    }
    for (int i = 0; i < count; ++i) {
      const auto &d = displays[i];
      if (requested && d.id != requested)
        continue;
      if (!selected_.id || d.primary)
        selected_ = d;
    }
    if (!selected_.id)
      return false;
    selected = selected_;
    width_ = selected_.width & ~1;
    height_ = selected_.height & ~1;
    if (width_ < 2 || height_ < 2 || width_ > 16384 || height_ > 16384 ||
        width_ * height_ > 40000000)
      return false;
    nv12_.resize(width_ * height_ * 3 / 2);
    worker_ = std::thread(&X11::run, this, fps, frame, user);
    return true;
  }

  int status() const override { return status_.load(); }

  ~X11() override {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      stopping_ = true;
    }
    wake_.notify_one();
    if (worker_.joinable())
      worker_.join();
  }
};
} // namespace iris::linux_capture

using namespace iris::linux_capture;

// The same conservative policy is consulted before approval and again at
// capture start. Never fall back to XWayland if the portal cannot be opened.
extern "C" int iris_capture_view_only(void) {
  const char *kind = std::getenv("XDG_SESSION_TYPE");
  return std::getenv("WAYLAND_DISPLAY") || std::getenv("WAYLAND_SOCKET") ||
         (kind && std::string_view(kind) != "x11") || !std::getenv("DISPLAY");
}

extern "C" void *iris_capture_start_wayland(int fps, Callback frame, void *user,
                                            int control) {
  try {
    if (!frame || fps < 1 || fps > 144 || (control != 0 && control != 1) ||
        !iris_capture_view_only())
      return nullptr;
    return start_wayland(fps, frame, user, control != 0).release();
  } catch (...) {
    return nullptr;
  }
}

extern "C" int iris_capture_input(void *handle, int kind, int a, int b, int c, int d) {
  try {
    return handle && static_cast<Capture *>(handle)->input({kind, a, b, c, d}) ? 0 : -1;
  } catch (...) {
    return -1;
  }
}

extern "C" int iris_capture_displays(IrisDisplay *output, int capacity) {
  try {
    if (iris_capture_view_only())
      return -1;
    if (!output || capacity <= 0)
      return 0;
    return X11().list(output, capacity);
  } catch (...) {
    return 0;
  }
}

extern "C" void *iris_capture_start(int fps, Callback frame, void *user) {
  if (iris_capture_view_only())
    return iris_capture_start_wayland(fps, frame, user, 0);
  IrisDisplay selected{};
  return iris_capture_start_on(fps, frame, user, 0, &selected);
}

extern "C" void *iris_capture_start_on(int fps, Callback frame, void *user,
                                        uint64_t requested, IrisDisplay *selected) {
  try {
    if (!frame || fps < 1 || fps > 144 || !selected || iris_capture_view_only())
      return nullptr;
    auto capture = std::make_unique<X11>();
    if (!capture->start(fps, frame, user, requested, *selected))
      return nullptr;
    return static_cast<Capture *>(capture.release());
  } catch (...) {
    return nullptr;
  }
}

extern "C" void iris_capture_timing(void *handle, IrisStageTiming *result) {
  if (handle && result)
    *result = static_cast<Capture *>(handle)->timing.snapshot();
}

extern "C" void iris_capture_stop(void *handle) {
  delete static_cast<Capture *>(handle);
}

extern "C" int iris_capture_status(void *handle) {
  return handle ? static_cast<Capture *>(handle)->status() : -1;
}
#endif
