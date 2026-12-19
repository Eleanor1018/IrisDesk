// All session calls are serialized by DeskModel. The Android UI thread only
// takes an extra ANativeWindow reference while its Java Surface is still valid.
#include <android/native_window_jni.h>
#include <jni.h>
#include <libyuv.h>
#include <minirtc.h>

#include <array>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <new>

#include "iris_mobile.h"

namespace {
// The Rust frame is borrowed only until the callback returns. Keep one
// session-local NV12 frame so a replacement Surface can draw a static desktop.
struct Frame {
  std::unique_ptr<uint8_t[]> bytes;
  int width = 0;
  int height = 0;

  bool replace(const uint8_t *nv12, int w, int h) {
    if (!nv12 || w < 2 || h < 2 || w > 16384 || h > 16384 ||
        (w | h) % 2 != 0 || w * h > 40000000)
      return false;
    const size_t size = static_cast<size_t>(w) * h * 3 / 2;
    if (w != width || h != height) {
      bytes.reset(new (std::nothrow) uint8_t[size]);
      if (!bytes)
        return false;
      width = w;
      height = h;
    }
    std::memcpy(bytes.get(), nv12, size);
    return true;
  }
};

struct Viewer {
  IrisMobile *core = nullptr;
  Frame frame;
};

Viewer *viewer(jlong handle) { return reinterpret_cast<Viewer *>(handle); }
IrisMobile *client(jlong handle) {
  return handle ? viewer(handle)->core : nullptr;
}

// Java strings use modified UTF-8 in JNI. Accept explicit UTF-8 bytes so
// supplementary characters reach Rust intact, and reject embedded NULs.
template <size_t Limit>
struct Utf8 {
  char bytes[Limit + 1]{};
  bool read(JNIEnv *env, jbyteArray input) {
    if (!input)
      return false;
    auto size = env->GetArrayLength(input);
    if (size < 0 || static_cast<size_t>(size) > Limit)
      return false;
    env->GetByteArrayRegion(input, 0, size, reinterpret_cast<jbyte *>(bytes));
    return !env->ExceptionCheck() && !std::memchr(bytes, 0, size);
  }
};

// Surfaces may be destroyed and recreated without ending a session.
struct Target {
  ANativeWindow *window;
  int width = 0;
  int height = 0;
  bool posted = false;

  ~Target() { ANativeWindow_release(window); }

  bool present(const Frame &frame) {
    const uint8_t *nv12 = frame.bytes.get();
    const int w = frame.width, h = frame.height;
    if (width != w || height != h) {
      if (ANativeWindow_setBuffersGeometry(window, w, h, WINDOW_FORMAT_RGBA_8888))
        return false;
      width = w;
      height = h;
    }
    ANativeWindow_Buffer b{};
    if (ANativeWindow_lock(window, &b, nullptr))
      return false;
    // Android RGBA byte order is libyuv ABGR on little-endian arm64.
    bool copied = b.bits && b.format == WINDOW_FORMAT_RGBA_8888 &&
                  b.width == w && b.height == h && b.stride >= w &&
                  b.stride <= INT32_MAX / 4 / h &&
                  libyuv::NV12ToABGR(nv12, w, nv12 + w * h, w,
                                     static_cast<uint8_t *>(b.bits), b.stride * 4,
                                     w, h) == 0;
    return ANativeWindow_unlockAndPost(window) == 0 && copied;
  }
};
} // namespace

extern "C" {
JNIEXPORT jint JNI_OnLoad(JavaVM *vm, void *) {
  return MiniRtcSetAndroidJavaVm(vm) == 0 ? JNI_VERSION_1_6 : JNI_ERR;
}

JNIEXPORT jlong JNICALL
Java_app_irisdesk_mobile_Native_open(JNIEnv *env, jobject, jbyteArray roots,
                                     jbyteArray server, jbyteArray invitation,
                                     jboolean hardware, jboolean relay) {
  Utf8<1024> pem;
  Utf8<250> address;
  Utf8<256> code;
  if (!pem.read(env, roots) || !address.read(env, server) ||
      !code.read(env, invitation) || !pem.bytes[0] ||
      setenv("SSL_CERT_FILE", pem.bytes, 1) != 0)
    return 0;
  std::unique_ptr<Viewer> session(new (std::nothrow) Viewer);
  if (!session)
    return 0;
  session->core = iris_mobile_open(address.bytes, code.bytes, "", hardware, relay);
  return session->core ? reinterpret_cast<jlong>(session.release()) : 0;
}

JNIEXPORT jint JNICALL
Java_app_irisdesk_mobile_Native_status(JNIEnv *env, jobject, jlong handle,
                                      jbyteArray out) {
  std::array<char, 4096> json{};
  int size = iris_mobile_status(client(handle), json.data(), json.size());
  if (size <= 0 || !out || size > env->GetArrayLength(out))
    return -1;
  env->SetByteArrayRegion(out, 0, size, reinterpret_cast<const jbyte *>(json.data()));
  return size;
}

JNIEXPORT jlong JNICALL
Java_app_irisdesk_mobile_Native_acquire(JNIEnv *env, jobject, jobject surface) {
  auto *window = surface ? ANativeWindow_fromSurface(env, surface) : nullptr;
  if (!window)
    return 0;
  auto *target = new (std::nothrow) Target{window};
  if (!target)
    ANativeWindow_release(window);
  return reinterpret_cast<jlong>(target);
}

JNIEXPORT void JNICALL
Java_app_irisdesk_mobile_Native_release(JNIEnv *, jobject, jlong window) {
  delete reinterpret_cast<Target *>(window);
}

// 0: no frame. -1: invalid handle or lost surface. Positive: width and height.
// Only onSurfaceTextureUpdated, never this return value, acknowledges display.
JNIEXPORT jlong JNICALL
Java_app_irisdesk_mobile_Native_render(JNIEnv *, jobject, jlong handle,
                                      jlong window) {
  auto *target = reinterpret_cast<Target *>(window);
  if (!target || !handle)
    return -1;
  auto &frame = viewer(handle)->frame;
  struct Update {
    Frame &frame;
    bool valid = false;
  } update{frame};
  const int result = iris_mobile_frame(
      client(handle),
      [](void *context, const uint8_t *nv12, int w, int h) {
        auto &update = *static_cast<Update *>(context);
        update.valid = update.frame.replace(nv12, w, h);
      },
      &update);
  if (result < 0 || (result > 0 && !update.valid))
    return -1;
  if (result == 0 && (target->posted || !frame.bytes))
    return 0;
  if (!target->present(frame))
    return -1;
  target->posted = true;
  return (static_cast<jlong>(target->width) << 32) | target->height;
}

JNIEXPORT jboolean JNICALL
Java_app_irisdesk_mobile_Native_presented(JNIEnv *, jobject, jlong handle) {
  return iris_mobile_presented(client(handle)) == 0;
}

JNIEXPORT jboolean JNICALL
Java_app_irisdesk_mobile_Native_input(JNIEnv *env, jobject, jlong handle,
                                     jbyteArray input) {
  Utf8<2048> action;
  return action.read(env, input) && iris_mobile_input(client(handle), action.bytes) == 0;
}

JNIEXPORT void JNICALL
Java_app_irisdesk_mobile_Native_close(JNIEnv *, jobject, jlong handle) {
  if (auto *session = viewer(handle)) {
    auto *core = session->core;
    iris_mobile_stop(core);
    delete session;
    iris_mobile_close(core);
  }
}
} // extern "C"
