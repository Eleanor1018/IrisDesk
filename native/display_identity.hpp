#pragma once

#include <cstddef>
#include <cstdint>

namespace iris::display {
// Local lookup tag for an OS output, independent of its position and mode.
// Never transmitted, persisted, or used in lieu of the OS authorization checks.
class Identity {
  uint64_t value_ = 14695981039346656037ull;

public:
  void append(const void *data, size_t length) {
    const auto *bytes = static_cast<const unsigned char *>(data);
    for (size_t i = 0; i < length; ++i) {
      value_ ^= bytes[i];
      value_ *= 1099511628211ull;
    }
  }

  void add(uint32_t value) { append(&value, sizeof(value)); }
  uint64_t id() const { return value_ ? value_ : 1; }
};
} // namespace iris::display
