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
#include <new>

#include "iris_mobile.h"

namespace {
IrisMobile *client(jlong handle) {
  return reinterpret_cast<IrisMobile *>(handle);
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

// A target never owns a borrowed MiniRTC frame. The single conversion writes
// into the producer buffer synchronously within iris_mobile_frame.
struct Target {
  ANativeWindow *window;
  int width = 0;
  int height = 0;
  bool posted = false;

  ~Target() { ANativeWindow_release(window); }

  bool present(const uint8_t *nv12, int w, int h) {
    if (!nv12 || w < 2 || h < 2 || w > 16384 || h > 16384 ||
        (w | h) % 2 != 0 || w * h > 40000000)
      return false;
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
  return reinterpret_cast<jlong>(
      iris_mobile_open(address.bytes, code.bytes, "", hardware, relay));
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
  if (!target)
    return -1;
  target->posted = false;
  int result = iris_mobile_frame(
      client(handle),
      [](void *context, const uint8_t *nv12, int w, int h) {
        auto &screen = *static_cast<Target *>(context);
        screen.posted = screen.present(nv12, w, h);
      },
      target);
  if (result <= 0)
    return result;
  if (!target->posted)
    return -1;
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
  iris_mobile_stop(client(handle));
  iris_mobile_close(client(handle));
}
} // extern "C"
