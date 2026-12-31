// Offline macOS check. After preparing MiniRTC, run from .native/minirtc:
// xmake build -j 1 iris_test_capture && xmake run iris_test_capture
// No peer, display, permission request, socket or viewer is created.
#include "capture_pixel_buffer.hpp"
#include "capture_timing.hpp"
#include "openh264_decoder.h"
#include "openh264_encoder.h"
#include "video_toolbox_encoder.h"

#include <algorithm>
#include <chrono>
#include <cstdlib>
#include <future>
#include <iostream>
#include <thread>
#include <vector>

namespace {
using namespace minirtc;
constexpr int w = 672, h = 384;
using namespace std::chrono_literals;

#define CHECK(condition) do { if (!(condition)) { \
  std::cerr << "line " << __LINE__ << ": " #condition "\n"; std::exit(1); \
} } while (false)

CVPixelBufferRef surface(bool shared) {
  auto attrs = CFDictionaryCreateMutable(nullptr, 0, &kCFTypeDictionaryKeyCallBacks,
                                         &kCFTypeDictionaryValueCallBacks);
  if (shared) {
    auto empty = CFDictionaryCreate(nullptr, nullptr, nullptr, 0,
                                    &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFDictionarySetValue(attrs, kCVPixelBufferIOSurfacePropertiesKey, empty);
    CFRelease(empty);
  }
  CVPixelBufferRef pb = nullptr;
  CHECK(CVPixelBufferCreate(nullptr, w, h, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                            attrs, &pb) == kCVReturnSuccess);
  CFRelease(attrs);
  CVBufferSetAttachment(pb, kCVImageBufferYCbCrMatrixKey,
                        kCVImageBufferYCbCrMatrix_ITU_R_601_4, kCVAttachmentMode_ShouldPropagate);
  CHECK(CVPixelBufferLockBaseAddress(pb, 0) == kCVReturnSuccess);
  for (size_t i = 0; i < 2; ++i) {
    auto *data = static_cast<uint8_t *>(CVPixelBufferGetBaseAddressOfPlane(pb, i));
    const auto stride = CVPixelBufferGetBytesPerRowOfPlane(pb, i);
    for (size_t row = 0; row < CVPixelBufferGetHeightOfPlane(pb, i); ++row) {
      std::fill_n(data + row * stride, stride, 0);
      std::fill_n(data + row * stride, w, i ? 128 : 72);
    }
  }
  CVPixelBufferUnlockBaseAddress(pb, 0);
  return pb;
}

void packed_callback() {
  iris::capture::PixelBuffers buffers;
  auto pb = surface(true);
  int count = 0;
  iris::capture::Output out{[](void *user, const unsigned char *nv12, int x, int y) {
    CHECK(x == w && y == h && nv12[w * h - 1] == 72 && nv12[w * h] == 128);
    ++*static_cast<int *>(user);
  }, nullptr, &count};
  iris::capture::Timing timing;
  CHECK(timing.snapshot().samples == 0);
  for (int i = 0; i < 2; ++i) {
    const auto start = std::chrono::steady_clock::now();
    CHECK(buffers.deliver(out, pb, w, h));
    timing.record(start);
  }
  auto stats = timing.snapshot();
  CHECK(count == 2 && stats.samples == 2 && stats.total_us >= stats.max_us);
  CVPixelBufferRelease(pb);
}

void surface_pressure() {
  using Buffers = iris::capture::PixelBuffers;
  std::vector<NativeVideoFrameRef> held;
  {
    Buffers buffers;
    iris::capture::Output output{nullptr, [](void *user, const void *sample, int, int) {
      static_cast<std::vector<NativeVideoFrameRef> *>(user)->emplace_back(
          static_cast<const MiniRtcNativeVideoFrame *>(sample));
    }, &held};
    const auto submit = [&](bool bt709 = false) {
      auto pb = surface(true);
      if (bt709)
        CVBufferSetAttachment(pb, kCVImageBufferYCbCrMatrixKey,
                              kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                              kCVAttachmentMode_ShouldPropagate);
      CHECK(buffers.deliver(output, pb, w, h));
      CVPixelBufferRelease(pb);
      return held.back().Get()->type;
    };
    CHECK(submit(true) == MiniRtcNativeVideoFrameCpuNv12);
    for (unsigned i = 0; i < Buffers::max_held; ++i)
      CHECK(submit() == MiniRtcNativeVideoFrameCVPixelBuffer);
    // The two-buffer idle cache must not cap the number of live frames.
    for (int i = 0; i < 6; ++i)
      CHECK(submit() == MiniRtcNativeVideoFrameCpuNv12);
    auto repeat = held[1];
    held[1].Reset();
    CHECK(submit() == MiniRtcNativeVideoFrameCpuNv12);
    std::thread([ref = std::move(repeat)]() mutable { ref.Reset(); }).join();
    CHECK(submit() == MiniRtcNativeVideoFrameCVPixelBuffer);
  }
  // Both the surface budget and the CPU pool can outlive their capture.
  std::thread([frames = std::move(held)] {
    for (const auto &frame : frames) {
      if (!frame) continue;
      RawFrame queued(*frame.Get());
      CHECK(queued.MaterializeNativeFrame() && queued.Buffer()[w * h - 1] == 72);
    }
  }).join();
}

RawFrame captured(bool shared) {
  iris::capture::PixelBuffers buffers;
  auto pb = surface(shared);
  void *held = nullptr;
  iris::capture::Output output{nullptr, [](void *user, const void *sample, int x, int y) {
    CHECK(!iris_frame_retain(sample, x + 2, y));
    *static_cast<void **>(user) = iris_frame_retain(sample, x, y);
  }, &held};
  CHECK(!buffers.deliver(output, pb, w, h - 2));
  CHECK(!held);
  CHECK(buffers.deliver(output, pb, w, h));
  CHECK(held);
  CVPixelBufferRelease(pb);
  const auto *frame = static_cast<NativeVideoFrameRef *>(held)->Get();
  if (shared) {
    CHECK(frame->type == MiniRtcNativeVideoFrameCVPixelBuffer);
    CHECK(frame->payload.cv_pixel_buffer == pb);
  } else {
    CHECK(frame->type == MiniRtcNativeVideoFrameCpuNv12);
    auto other = output.acquire(w, h);
    CHECK(other && other->YPlane() != frame->payload.cpu_nv12.y_plane);
  }
  std::vector<uint8_t> snapshot(w * h * 3 / 2);
  CHECK(iris_frame_copy_nv12(held, snapshot.data(), snapshot.size() - 1, w, h) != 0);
  CHECK(iris_frame_copy_nv12(held, snapshot.data(), snapshot.size(), h, w) != 0);
  CHECK(iris_frame_copy_nv12(held, snapshot.data(), snapshot.size(), w, h) == 0);
  CHECK(snapshot[w * h - 1] == 72 && snapshot.back() == 128);
  RawFrame queued(*frame);
  iris_frame_release(held);
  return queued;
}

void roundtrip(MediaCodec &encoder, RawFrame input, const std::shared_ptr<SystemClock> &clock) {
  OpenH264Decoder decoder(clock);
  CHECK(decoder.Init() == 0);
  bool decoded = false;
  const auto width = input.Width(), height = input.Height();
  const auto pts = clock->CurrentTimeUs();
  // Some backends need a second frame to drain the initial keyframe.
  for (int i = 0; i < 3 && !decoded; ++i) {
    auto result = std::make_shared<std::promise<std::unique_ptr<ReceivedFrame>>>();
    auto encoded = result->get_future();
    input.SetCapturedTimestamp(pts + i * 33333);
    CHECK(encoder.Encode(input, [result](const EncodedFrame &frame) {
      result->set_value(std::make_unique<ReceivedFrame>(frame.Buffer(), frame.Size()));
      return 0;
    }) == 0);
    CHECK(encoded.wait_for(5s) == std::future_status::ready);
    auto payload = encoded.get();
    CHECK(payload && payload->Size() > 0);
    CHECK(decoder.Decode(std::move(payload), [&](const DecodedFrame *out) {
      CHECK(out && out->DecodedWidth() == width && out->DecodedHeight() == height);
      CHECK(out->Buffer() && std::abs(int(out->Buffer()[width * height - 1]) - 72) <= 5);
      decoded = true;
    }) >= 0);
  }
  CHECK(decoded);
  std::cout << encoder.GetEncoderName() << " " << width << "x" << height << " decoded\n";
}
} // namespace

int main() {
  auto clock = std::make_shared<SystemClock>();
  packed_callback();
  surface_pressure();
  auto source = captured(true);
  CHECK(!source.Buffer());
  auto fallback = captured(false);
  CHECK(fallback.MaterializeNativeFrame());
  auto cpu = source;
  CHECK(cpu.MaterializeNativeFrame());
  CHECK(cpu.Size() == w * h * 3 / 2);
  CHECK(std::equal(cpu.Buffer(), cpu.Buffer() + cpu.Size(), fallback.Buffer()));
  CHECK(std::all_of(cpu.Buffer(), cpu.Buffer() + w * h, [](uint8_t y) { return y == 72; }));
  CHECK(std::all_of(cpu.Buffer() + w * h, cpu.Buffer() + cpu.Size(),
                    [](uint8_t uv) { return uv == 128; }));

  MediaCodecConfig config;
  config.init_width = w;
  config.init_height = h;
  config.max_frame_rate = 30;
  config.relay_path = true; // Select the hardware-required VT session locally.
  VideoToolboxEncoder vt(clock);
  CHECK(vt.Init(config) == 0);
  // Neither encoding nor VT scaling may materialize the source.
  auto descriptor = *source.NativeFrame();
  descriptor.copy_to_nv12 = [](void *, uint8_t *, size_t) -> int { std::abort(); };
  RawFrame native(descriptor);
  roundtrip(vt, native, clock);
  CHECK(vt.SupportsLargeRelayKeyframes()); // Only set for a hardware session.
  CHECK(vt.TryScaleNativeFrame(native, w / 2, h / 2));
  CHECK(!native.Buffer() && native.NativeFrame() && native.Width() == w / 2);
  roundtrip(vt, std::move(native), clock);
  OpenH264Encoder software(clock);
  CHECK(software.Init(config) == 0);
  roundtrip(software, std::move(cpu), clock);
}
