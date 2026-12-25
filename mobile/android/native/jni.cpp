// All session calls are serialized by DeskModel. The Android UI thread only
// takes an extra ANativeWindow reference while its Java Surface is still valid.
#include <android/native_window_jni.h>
#include <jni.h>
#include <libyuv.h>
#include <minirtc.h>
#include <openssl/crypto.h>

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

struct Seed {
  std::array<uint8_t, 32> bytes{};
  ~Seed() { OPENSSL_cleanse(bytes.data(), bytes.size()); }
  bool read(JNIEnv *env, jbyteArray input) {
    if (!input || env->GetArrayLength(input) != 32)
      return false;
    env->GetByteArrayRegion(input, 0, 32, reinterpret_cast<jbyte *>(bytes.data()));
    return !env->ExceptionCheck();
  }
};

bool rootsReady(JNIEnv *env, jbyteArray input) {
  Utf8<1024> pem;
  if (!pem.read(env, input) || !pem.bytes[0])
    return false;
  // The app atomically refreshes the same private file. Avoid mutating
  // environ while the foreground directory thread negotiates TLS.
  const char *path = std::getenv("SSL_CERT_FILE");
  return path ? std::strcmp(path, pem.bytes) == 0
              : setenv("SSL_CERT_FILE", pem.bytes, 1) == 0;
}

jint copyOut(JNIEnv *env, jbyteArray out, const char *bytes, int size) {
  if (size <= 0 || !out || size > env->GetArrayLength(out))
    return -1;
  env->SetByteArrayRegion(out, 0, size, reinterpret_cast<const jbyte *>(bytes));
  return env->ExceptionCheck() ? -1 : size;
}

// Surfaces may be destroyed and recreated without ending a session.
struct Target {
  ANativeWindow *window;
  int width = 0;
  int height = 0;
  jint postedEpoch = 0;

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
  Utf8<250> address;
  Utf8<256> code;
  if (!address.read(env, server) || !code.read(env, invitation) ||
      !rootsReady(env, roots))
    return 0;
  return reinterpret_cast<jlong>(
      iris_mobile_open(address.bytes, code.bytes, "", hardware, relay));
}

JNIEXPORT jint JNICALL
Java_app_irisdesk_mobile_Native_endpoint(JNIEnv *env, jobject, jbyteArray server,
                                        jbyteArray out) {
  Utf8<250> address;
  std::array<char, 251> result{};
  if (!address.read(env, server))
    return -1;
  int size = iris_mobile_endpoint(address.bytes, result.data(), result.size());
  return copyOut(env, out, result.data(), size);
}

JNIEXPORT jlong JNICALL
Java_app_irisdesk_mobile_Native_directory(JNIEnv *env, jobject, jbyteArray roots,
                                         jbyteArray seed, jbyteArray server,
                                         jbyteArray peers) {
  Utf8<250> address;
  Utf8<128 * 65> ids;
  Seed key;
  if (!address.read(env, server) || !ids.read(env, peers) ||
      !key.read(env, seed) || !rootsReady(env, roots))
    return 0;
  return reinterpret_cast<jlong>(
      iris_mobile_directory(key.bytes.data(), address.bytes, ids.bytes));
}

JNIEXPORT jint JNICALL
Java_app_irisdesk_mobile_Native_snapshot(JNIEnv *env, jobject, jlong directory,
                                        jbyteArray out) {
  std::array<char, 16384> json{};
  int size = iris_mobile_snapshot(reinterpret_cast<IrisDirectory *>(directory),
                                  json.data(), json.size());
  return copyOut(env, out, json.data(), size);
}

JNIEXPORT void JNICALL
Java_app_irisdesk_mobile_Native_signOut(JNIEnv *, jobject, jlong directory) {
  iris_mobile_sign_out(reinterpret_cast<IrisDirectory *>(directory));
}

JNIEXPORT jlong JNICALL
Java_app_irisdesk_mobile_Native_pair(JNIEnv *env, jobject, jbyteArray roots,
                                    jbyteArray seed, jbyteArray server,
                                    jbyteArray invitation, jboolean hardware,
                                    jboolean relay) {
  Utf8<250> address;
  Utf8<256> code;
  Seed key;
  if (!address.read(env, server) || !code.read(env, invitation) ||
      !key.read(env, seed) || !rootsReady(env, roots))
    return 0;
  return reinterpret_cast<jlong>(iris_mobile_pair(
      key.bytes.data(), address.bytes, code.bytes, hardware, relay));
}

JNIEXPORT jlong JNICALL
Java_app_irisdesk_mobile_Native_dial(JNIEnv *env, jobject, jlong directory,
                                    jbyteArray peer, jboolean hardware,
                                    jboolean relay) {
  Utf8<64> id;
  if (!id.read(env, peer))
    return 0;
  return reinterpret_cast<jlong>(iris_mobile_dial(
      reinterpret_cast<IrisDirectory *>(directory), id.bytes, hardware, relay));
}

JNIEXPORT jint JNICALL
Java_app_irisdesk_mobile_Native_status(JNIEnv *env, jobject, jlong handle,
                                      jbyteArray out) {
  std::array<char, 4096> json{};
  int size = iris_mobile_status(client(handle), json.data(), json.size());
  return copyOut(env, out, json.data(), size);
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
                                      jlong window, jint epoch) {
  auto *target = reinterpret_cast<Target *>(window);
  if (!target || !handle)
    return -1;
  // libyuv reads directly from the borrowed Rust sample. The callback
  // does not retain it, and no display mutex is held during the blit.
  struct Update {
    Target *target;
    bool posted = false;
  } update{target};
  const int result = iris_mobile_surface_at(
      client(handle), epoch, target->postedEpoch != epoch,
      [](void *context, const uint8_t *nv12, int w, int h) {
        auto &update = *static_cast<Update *>(context);
        update.posted = update.target->present(nv12, w, h);
      },
      &update);
  if (result <= 0)
    return result;
  if (!update.posted)
    return -1;
  target->postedEpoch = epoch;
  return (static_cast<jlong>(target->width) << 32) | target->height;
}

JNIEXPORT jboolean JNICALL
Java_app_irisdesk_mobile_Native_presented(JNIEnv *, jobject, jlong handle,
                                         jint epoch) {
  const int result = iris_mobile_presented_at(client(handle), epoch);
  return result == 0 || result == -2;
}

JNIEXPORT jboolean JNICALL
Java_app_irisdesk_mobile_Native_input(JNIEnv *env, jobject, jlong handle,
                                     jbyteArray input, jint epoch) {
  Utf8<2048> action;
  if (!action.read(env, input))
    return false;
  const int result = iris_mobile_input_at(client(handle), epoch, action.bytes);
  return result == 0 || result == -2;
}

JNIEXPORT void JNICALL
Java_app_irisdesk_mobile_Native_close(JNIEnv *, jobject, jlong handle) {
  iris_mobile_close(client(handle));
}
} // extern "C"
