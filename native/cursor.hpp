#pragma once

#include <cstddef>
#include <cstdint>

namespace iris::cursor {
// Both capture paths produce little-endian BGRA before the NV12 conversion.
// XFixes returns premultiplied channels. DXGI additionally supports two masks.
enum class Format { Color, Premultiplied, MaskedColor, Monochrome };

struct Shape {
  static constexpr uint32_t max_side = 1024;
  static constexpr size_t max_bytes = max_side * max_side * 4;

  Format format;
  uint32_t width, height, pitch;
  const uint8_t *data;
  size_t size;

  // x and y locate the top left of the shape in the upright desktop.
  void draw(uint8_t *desktop, int w, int h, int stride, int x, int y) const {
    const bool mono = format == Format::Monochrome;
    if (!desktop || !data || !width || !height || width > max_side ||
        height > (mono ? 2 : 1) * max_side || (mono && height % 2) ||
        pitch < (mono ? (width + 7) / 8 : width * 4) ||
        uint64_t(pitch) * height > size || size > max_bytes ||
        w <= 0 || h <= 0 || stride / 4 < w)
      return;

    // DXGI stacks the AND and XOR planes vertically in a monochrome shape.
    const int rows = static_cast<int>(mono ? height / 2 : height);
    const int cols = static_cast<int>(width);
    if (x <= -cols || x >= w || y <= -rows || y >= h)
      return;
    const int left = x < 0 ? -x : 0;
    for (int j = y < 0 ? -y : 0; j < rows && j + y < h; ++j) {
      const auto *line = data + size_t(j) * pitch;
      auto *dst = desktop + size_t(j + y) * stride + size_t(x + left) * 4;
      for (int i = left; i < cols && i + x < w; ++i, dst += 4) {
        if (mono) {
          const unsigned bit = 0x80u >> (i % 8);
          const int keep = line[i / 8] & bit ? 255 : 0;
          const int flip = line[rows * pitch + i / 8] & bit ? 255 : 0;
          for (int c = 0; c < 3; ++c)
            dst[c] = (dst[c] & keep) ^ flip;
          continue;
        }
        const auto *src = line + i * 4;
        const int alpha = src[3];
        if (format == Format::MaskedColor) {
          for (int c = 0; c < 3; ++c)
            dst[c] = alpha ? (dst[c] ^ src[c]) : src[c];
        } else if (alpha) {
          const int weight = format == Format::Premultiplied ? 255 : alpha;
          for (int c = 0; c < 3; ++c) {
            const int value = (src[c] * weight + dst[c] * (255 - alpha) + 127) / 255;
            dst[c] = static_cast<uint8_t>(value > 255 ? 255 : value);
          }
        }
      }
    }
  }
};
} // namespace iris::cursor
