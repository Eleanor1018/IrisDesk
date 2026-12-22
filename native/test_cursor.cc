// Pure pixel tests, no capture device or display server required.
#include "cursor.hpp"

#include <array>
#include <cassert>
#include <climits>

namespace {
using iris::cursor::Format;
using iris::cursor::Shape;
using Pixel = std::array<uint8_t, 4>;
constexpr Pixel gray{100, 100, 100, 42};

void color() {
  Pixel dst = gray;
  const uint8_t color[] = {200, 0, 100, 128};
  const uint8_t premultiplied[] = {100, 0, 50, 128};
  const uint8_t hidden[] = {255, 255, 255, 0};
  const auto blend = [&](Format format, const uint8_t *data) {
    dst = gray;
    Shape{format, 1, 1, 4, data, 4}.draw(dst.data(), 1, 1, 4, 0, 0);
  };
  blend(Format::Color, color);
  assert((dst == Pixel{150, 50, 100, 42}));
  blend(Format::Premultiplied, premultiplied);
  assert((dst == Pixel{150, 50, 100, 42}));
  blend(Format::Premultiplied, hidden);
  assert(dst == gray);
  blend(Format::Color, hidden);
  assert(dst == gray);
}

void masks() {
  uint8_t masked[] = {5, 8, 13, 0, 255, 0, 13, 255};
  std::array<Pixel, 2> row{gray, gray};
  Shape{Format::MaskedColor, 2, 1, 8, masked, sizeof(masked)}
      .draw(row[0].data(), 2, 1, 8, 0, 0);
  assert((row[0] == Pixel{5, 8, 13, 42}));
  assert((row[1] == Pixel{155, 100, 105, 42}));

  // AND and XOR in separate, padded rows. Columns 0..3 correspond to
  // black, white, original and inverted. Column 8 crosses a byte boundary.
  const uint8_t mono[] = {0x30, 0x80, 0, 0x50, 0x80, 0};
  const Shape cursor{Format::Monochrome, 9, 2, 3, mono, sizeof(mono)};
  std::array<Pixel, 9> pixels;
  pixels.fill(gray);
  cursor.draw(pixels[0].data(), 9, 1, 36, 0, 0);
  assert((pixels[0] == Pixel{0, 0, 0, 42}));
  assert((pixels[1] == Pixel{255, 255, 255, 42}));
  assert(pixels[2] == gray);
  assert((pixels[3] == Pixel{155, 155, 155, 42}));
  assert(pixels[8] == pixels[3]);
  Pixel dst = gray;
  cursor.draw(dst.data(), 1, 1, 4, -8, 0);
  assert(dst == pixels[8]);
}

void clipping() {
  const uint8_t data[] = {1, 2, 3, 255, 4, 5, 6, 255, 0, 0, 0, 0,
                          7, 8, 9, 255, 2, 3, 4, 255, 0, 0, 0, 0};
  const Shape cursor{Format::Premultiplied, 2, 2, 12, data, sizeof(data)};
  std::array<Pixel, 6> pixels;
  pixels.fill(gray);
  // A hotspot at (1,1) placed at the top-left of the monitor.
  cursor.draw(pixels[0].data(), 2, 2, 12, -1, -1);
  cursor.draw(pixels[0].data(), 2, 2, 12, 1, 1);
  assert((pixels[0] == Pixel{2, 3, 4, 42}));
  assert((pixels[4] == Pixel{1, 2, 3, 42}));
  for (auto i : {1, 2, 3, 5})
    assert(pixels[i] == gray);
  const auto before = pixels;
  for (auto i : {INT_MIN, -2, 2, INT_MAX}) {
    cursor.draw(pixels[0].data(), 2, 2, 12, 0, i);
    cursor.draw(pixels[0].data(), 2, 2, 12, i, 0);
  }
  for (const auto &invalid : {
           Shape{Format::Color, 2, 2, 12, data, 12},
           Shape{Format::Color, 2, 2, 7, data, sizeof(data)},
           Shape{Format::Monochrome, 2, 3, 1, data, sizeof(data)},
           Shape{Format::Color, UINT32_MAX, 1, 4, data, sizeof(data)},
           Shape{Format::Color, 1, 2, UINT32_MAX, data, sizeof(data)}})
    invalid.draw(pixels[0].data(), 2, 2, 12, 0, 0);
  assert(pixels == before);
}
} // namespace

int main() {
  color();
  masks();
  clipping();
}
