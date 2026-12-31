#pragma once

#include "capture_frame.hpp"
#include "cv_pixel_buffer_frame.h"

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

inline bool deliver(Output &out, CVPixelBufferRef pb, int width, int height) {
  if (!valid_nv12(pb, width, height))
    return false;
  if (out.native && CVPixelBufferGetIOSurface(pb) &&
      !minirtc::PixelColor(pb).NeedsConversion()) {
    // No base-address lock or CPU read. VT may also scale this surface.
    out.emit(minirtc::DescribePixelBuffer(pb));
    return true;
  }

  // Non-shareable storage, a different SDR matrix/range, or a packed caller.
  // Normalize to BT.601 video range just once, even across static retries.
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
} // namespace iris::capture
