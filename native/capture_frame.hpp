#pragma once

#include "capture.h"
#include "native_nv12_frame.h"
#include "native_video_frame.h"

#include <memory>

namespace iris::capture {
using PackedSample = void (*)(void *, const unsigned char *, int, int);

struct Release {
  void operator()(minirtc::NativeNv12Frame *frame) const { frame->Release(); }
};
using PackedFrame = std::unique_ptr<minirtc::NativeNv12Frame, Release>;

// Keep the legacy packed callback available for standalone capture clients.
// MiniRTC descriptors are borrowed, including descriptors built on the stack.
struct Output {
  PackedSample packed;
  IrisNativeSample native;
  void *user;

  void emit(const MiniRtcNativeVideoFrame &frame) const {
    if (native)
      native(user, &frame, frame.width, frame.height);
    else
      packed(user, frame.payload.cpu_nv12.y_plane, frame.width, frame.height);
  }

  PackedFrame acquire(int width, int height) {
    // The limit counts cached free buffers only. Acquire allocates when
    // empty and never waits for outstanding references to be released.
    if (!pool)
      pool = minirtc::NativeNv12FramePool::Create(2);
    return PackedFrame(pool->Acquire(width, height));
  }

  std::shared_ptr<minirtc::NativeNv12FramePool> pool{};
};
} // namespace iris::capture
