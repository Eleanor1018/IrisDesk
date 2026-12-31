#pragma once

#include "capture_frame.hpp"
#include "cv_pixel_buffer_frame.h"

#include <atomic>
#include <new>

namespace iris::capture {

// Validate visible geometry before publishing a descriptor. Row padding is
// normal for IOSurfaces. MiniRTC's CPU fallback copies each plane by stride.
inline bool valid_nv12(CVPixelBufferRef pb, size_t w, size_t h) {
  if (!pb || w < 2 || h < 2 || ((w | h) & 1) ||
      CVPixelBufferGetWidth(pb) != w || CVPixelBufferGetHeight(pb) != h ||
      !CVPixelBufferIsPlanar(pb) || CVPixelBufferGetPlaneCount(pb) != 2)
    return false;
  const auto format = CVPixelBufferGetPixelFormatType(pb);
  return (format == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange ||
          format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) &&
         CVPixelBufferGetWidthOfPlane(pb, 0) == w &&
         CVPixelBufferGetHeightOfPlane(pb, 0) == h &&
         CVPixelBufferGetWidthOfPlane(pb, 1) == w / 2 &&
         CVPixelBufferGetHeightOfPlane(pb, 1) == h / 2 &&
         CVPixelBufferGetBytesPerRowOfPlane(pb, 0) >= w &&
         CVPixelBufferGetBytesPerRowOfPlane(pb, 1) >= w;
}

// ScreenCaptureKit cannot reuse surfaces retained by the application. Count
// distinct samples, not references: a repeat and its queued encode share one
// slot. Only the serial sample queue acquires slots. Any worker can return one.
class PixelBuffers {
  using Count = std::atomic<unsigned>;
  std::shared_ptr<Count> held_ = std::make_shared<Count>(0);

  struct Surface {
    std::shared_ptr<Count> held;
    CVPixelBufferRef image;
    Count refs{1};

    static void retain(void *ptr) {
      static_cast<Surface *>(ptr)->refs.fetch_add(1, std::memory_order_relaxed);
    }
    static void release(void *ptr) {
      auto *self = static_cast<Surface *>(ptr);
      if (self->refs.fetch_sub(1, std::memory_order_acq_rel) == 1) {
        CVPixelBufferRelease(self->image);
        self->held->fetch_sub(1, std::memory_order_release);
        delete self;
      }
    }
    static int copy(void *ptr, uint8_t *dst, size_t size) {
      return minirtc::CopyPixelBufferToNv12(static_cast<Surface *>(ptr)->image, dst, size);
    }
  };

public:
  // Leave room for a new sample and an asynchronous VT input. The encoder
  // may retain the pixel buffer independently of the MiniRTC descriptor.
  static constexpr unsigned queue_depth = 5;
  static constexpr unsigned max_held = queue_depth - 2;

  bool deliver(Output &out, CVPixelBufferRef pb, int width, int height) {
    if (!valid_nv12(pb, width, height))
      return false;
    if (out.native && held_->load(std::memory_order_acquire) < max_held &&
        CVPixelBufferGetIOSurface(pb) && !minirtc::PixelColor(pb).NeedsConversion()) {
      // No base-address lock or CPU read. VT may also scale this surface.
      auto *owner = new (std::nothrow) Surface{held_, pb};
      if (!owner)
        return false;
      CVPixelBufferRetain(pb);
      held_->fetch_add(1, std::memory_order_relaxed);
      auto frame = minirtc::DescribePixelBuffer(pb);
      frame.owner = owner;
      frame.retain = &Surface::retain;
      frame.release = &Surface::release;
      frame.copy_to_nv12 = &Surface::copy;
      out.emit(frame);
      Surface::release(owner);
      return true;
    }

    // Under pressure copy only this input, then retry native on the next
    // sample. Never wait for a refresh or a codec to return a surface.
    try {
      auto frame = out.acquire(width, height);
      if (!frame || minirtc::CopyPixelBufferToNv12(pb, frame->YPlane(), frame->Size()))
        return false;
      out.emit(*frame->Descriptor());
      return true;
    } catch (...) {
      return false;
    }
  }
};
} // namespace iris::capture
