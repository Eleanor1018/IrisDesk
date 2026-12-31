#pragma once

#include <libyuv.h>
#include <spa/buffer/buffer.h>
#include <spa/param/video/format-utils.h>

#include <chrono>
#include <cstdint>
#include <vector>

namespace iris::linux_capture {
// Use mapped CPU buffers only. PipeWire owns the source until queue_buffer.
// The owned output retains the latest frame even when the compositor idles.
struct Pixels {
  spa_video_info_raw info{};
  std::vector<uint8_t> bytes;
  bool pending = false;
  std::chrono::steady_clock::duration conversion{};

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
    const auto start = std::chrono::steady_clock::now();
    if (convert(source, chunk.stride, y, width(), y + width() * height(),
                width(), width(), height()) != 0)
      return false;
    conversion = std::chrono::steady_clock::now() - start;
    pending = true;
    return true;
  }
};
} // namespace iris::linux_capture
