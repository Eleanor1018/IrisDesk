// Standalone regression test. This translation unit is excluded from the
// production *.cpp build. No display, bus, capture or PipeWire daemon needed.
#include "pixels_linux.hpp"

#include <cassert>

namespace {
using iris::linux_capture::Pixels;

bool configure(Pixels &pixels, spa_video_format layout, uint32_t w, uint32_t h) {
  spa_video_info_raw info{};
  info.format = layout;
  info.size = {w, h};
  alignas(8) uint8_t data[1024];
  spa_pod_builder builder;
  spa_pod_builder_init(&builder, data, sizeof(data));
  return pixels.configure(spa_format_video_raw_build(&builder, SPA_PARAM_Format, &info));
}

void check(spa_video_format layout) {
  Pixels pixels;
  assert(configure(pixels, layout, 5, 3));
  assert(pixels.width() == 4 && pixels.height() == 2 && pixels.bytes.size() == 12);
  assert(!configure(pixels, layout, 7, 3));
  assert(!configure(pixels, SPA_VIDEO_FORMAT_NV12, 5, 3));

  // Two red columns followed by two blue columns, with an odd trailing
  // column, a nonzero offset and padding after each row.
  constexpr int stride = 32, offset = 11;
  std::vector<uint8_t> data(3 * stride + offset);
  const bool bgra = layout == SPA_VIDEO_FORMAT_BGRA || layout == SPA_VIDEO_FORMAT_BGRx;
  for (int row = 0; row < 3; ++row) {
    auto *line = data.data() + offset + row * stride;
    for (int i = 0; i < 4; ++i) {
      const bool red = i < 2;
      line[4 * i + (red == bgra ? 2 : 0)] = 255;
    }
  }
  spa_buffer buffer{};
  spa_data plane{};
  spa_chunk chunk{};
  buffer.n_datas = 1;
  buffer.datas = &plane;
  plane.type = SPA_DATA_MemPtr;
  plane.data = data.data();
  plane.chunk = &chunk;
  plane.maxsize = data.size();
  chunk.stride = stride;
  chunk.offset = offset;
  chunk.size = stride * 3;
  assert(pixels.copy(&buffer) && pixels.pending);
  const auto &nv12 = pixels.bytes;
  assert(nv12[0] >= 80 && nv12[0] <= 84 && nv12[2] >= 39 && nv12[2] <= 43);
  assert(nv12[8] < 100 && nv12[9] > 220 && nv12[10] > 220 && nv12[11] < 120);

  pixels.pending = false;
  chunk.flags = SPA_CHUNK_FLAG_CORRUPTED;
  assert(pixels.copy(&buffer) && !pixels.pending);
  chunk.flags = 0;
  chunk.stride = -1;
  assert(!pixels.copy(&buffer));
  chunk.stride = stride;
  chunk.size = 47;
  assert(!pixels.copy(&buffer));
  chunk.size = stride * 3;
  chunk.offset = UINT32_MAX;
  assert(!pixels.copy(&buffer));
  chunk.offset = offset;
  plane.type = SPA_DATA_DmaBuf;
  assert(!pixels.copy(&buffer));
  plane.type = SPA_DATA_MemFd;

  spa_meta meta{};
  spa_meta_region region{};
  meta.type = SPA_META_VideoCrop;
  meta.size = sizeof(region);
  meta.data = &region;
  buffer.metas = &meta;
  buffer.n_metas = 1;
  region.region.size = {3, 3};
  assert(!pixels.copy(&buffer));
  region.region.size = {5, 3};
  assert(pixels.copy(&buffer));
  meta.size = 1;
  assert(!pixels.copy(&buffer));
}
} // namespace

int main() {
  for (auto layout : {SPA_VIDEO_FORMAT_BGRA, SPA_VIDEO_FORMAT_BGRx,
                      SPA_VIDEO_FORMAT_RGBA, SPA_VIDEO_FORMAT_RGBx})
    check(layout);
}
