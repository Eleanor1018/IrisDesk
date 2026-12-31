#if defined(_WIN32)
// DXGI returns the unrotated surface, including on portrait displays.
// https://learn.microsoft.com/windows/win32/direct3ddxgi/desktop-dup-api
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <wrl/client.h>
#include <wtsapi32.h>
#include <libyuv.h>
#define IRIS_CAPTURE_API __declspec(dllexport)
#include "capture_frame.hpp"
#include "capture_timing.hpp"
#include "cursor.hpp"
#include "display_identity.hpp"

#include <atomic>
#include <chrono>
#include <climits>
#include <cwchar>
#include <memory>
#include <new>
#include <thread>
#include <vector>

#ifdef _MSC_VER
#pragma comment(lib, "Wtsapi32.lib")
#endif

namespace {
using Microsoft::WRL::ComPtr;
using Clock = std::chrono::steady_clock;
using Callback = iris::capture::PackedSample;

bool interactive_desktop() {
  // Never attach the capture thread to another desktop or switch desktops.
  HDESK desktop = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS);
  if (!desktop)
    return false;
  wchar_t name[64]{};
  DWORD bytes = 0;
  const bool normal = GetUserObjectInformationW(
      desktop, UOI_NAME, name, sizeof(name), &bytes) &&
      std::wcscmp(name, L"Default") == 0;
  CloseDesktop(desktop);
  if (!normal)
    return false;

  LPWSTR data = nullptr;
  if (!WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE,
                                   WTS_CURRENT_SESSION, WTSSessionInfoEx,
                                   &data, &bytes))
    return false;
  auto *info = reinterpret_cast<WTSINFOEXW *>(data);
  const bool unlocked = info && bytes >= sizeof(*info) && info->Level == 1 &&
      info->Data.WTSInfoExLevel1.SessionState == WTSActive &&
      info->Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_UNLOCK;
  WTSFreeMemory(data);
  return unlocked;
}

// HMONITOR and \\.\DISPLAYn can be recycled when the primary display changes.
// Only a unique active monitor interface is eligible for automatic recovery.
uint64_t output_id(HMONITOR monitor, const wchar_t *device) {
  uint64_t result = 0;
  for (DWORD index = 0;; ++index) {
    DISPLAY_DEVICEW entry{};
    entry.cb = sizeof(entry);
    if (!EnumDisplayDevicesW(device, index, &entry, EDD_GET_DEVICE_INTERFACE_NAME))
      break;
    if (!(entry.StateFlags & DISPLAY_DEVICE_ACTIVE))
      continue;
    if (result || !entry.DeviceID[0]) {
      result = 0;
      break;
    }
    iris::display::Identity panel;
    panel.append(entry.DeviceID, std::wcslen(entry.DeviceID) * sizeof(wchar_t));
    result = panel.id() | 1;
  }
  // Virtual/mirrored outputs without a unique path can still be explicitly
  // selected. Mark their ephemeral identity as ineligible for reopening.
  return result ? result : static_cast<uint64_t>(reinterpret_cast<uintptr_t>(monitor)) << 1;
}

bool describe_display(HMONITOR monitor, IrisDisplay &display) {
  MONITORINFOEXW info{};
  info.cbSize = sizeof(info);
  if (!monitor || !GetMonitorInfoW(monitor, reinterpret_cast<MONITORINFO *>(&info)))
    return false;
  const RECT &rect = info.rcMonitor;
  const int width = rect.right - rect.left;
  const int height = rect.bottom - rect.top;
  if (width < 2 || height < 2)
    return false;
  display = {output_id(monitor, info.szDevice), static_cast<int>(rect.left),
             static_cast<int>(rect.top), width, height, width, height,
             (info.dwFlags & MONITORINFOF_PRIMARY) ? 1 : 0};
  return true;
}

struct DisplayList {
  IrisDisplay *output;
  int capacity;
  int used = 0;
};

BOOL CALLBACK enumerate(HMONITOR monitor, HDC, LPRECT, LPARAM data) {
  auto &list = *reinterpret_cast<DisplayList *>(data);
  if (list.used < list.capacity && describe_display(monitor, list.output[list.used]))
    ++list.used;
  return TRUE;
}

// A software cursor is already in the surface. A hardware cursor arrives
// separately, and DXGI reports its position and shape only when they change.
struct Pointer {
  DXGI_OUTDUPL_POINTER_POSITION position{};
  DXGI_OUTDUPL_POINTER_SHAPE_INFO info{};
  std::vector<uint8_t> bytes;

  void update(IDXGIOutputDuplication *output, const DXGI_OUTDUPL_FRAME_INFO &frame) {
    if (frame.LastMouseUpdateTime.QuadPart)
      position = frame.PointerPosition;
    const UINT size = frame.PointerShapeBufferSize;
    if (!size)
      return;
    bytes.clear();
    if (size > iris::cursor::Shape::max_bytes)
      return;
    try {
      bytes.resize(size);
    } catch (const std::bad_alloc &) {
      return;
    }
    UINT used = 0;
    if (FAILED(output->GetFramePointerShape(size, bytes.data(), &used, &info)) ||
        used > size)
      bytes.clear();
    else
      bytes.resize(used);
  }

  void draw(uint8_t *bgra, int width, int height, int stride) const {
    if (!position.Visible || bytes.empty())
      return;
    using iris::cursor::Format;
    Format format;
    switch (info.Type) {
    case DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR: format = Format::Color; break;
    case DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR: format = Format::MaskedColor; break;
    case DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME: format = Format::Monochrome; break;
    default: return;
    }
    const iris::cursor::Shape cursor{format, info.Width, info.Height, info.Pitch,
                                     bytes.data(), bytes.size()};
    // DXGI supplies the top-left point, already adjusted for the hotspot.
    cursor.draw(bgra, width, height, stride, position.Position.x, position.Position.y);
  }
};

struct Capture {
  ComPtr<IDXGIFactory1> factory;
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> context;
  ComPtr<IDXGIOutputDuplication> duplication;
  ComPtr<ID3D11Texture2D> staging;
  Pointer pointer;
  HMONITOR monitor = nullptr;
  IrisDisplay selected{};
  libyuv::RotationMode rotation = libyuv::kRotate0;
  std::vector<unsigned char> rotated;
  iris::capture::Output output{};
  iris::capture::Timing timing;
  int width = 0, height = 0;
  std::atomic<bool> stopping{false};
  std::atomic<int> status{0};
  std::thread worker;

  bool same_layout() const {
    MONITORINFO current{};
    current.cbSize = sizeof(current);
    const RECT &rect = current.rcMonitor;
    return factory->IsCurrent() && GetMonitorInfoW(monitor, &current) &&
        bool(current.dwFlags & MONITORINFOF_PRIMARY) == bool(selected.primary) &&
        rect.left == selected.x && rect.top == selected.y &&
        rect.right - rect.left == selected.width && rect.bottom - rect.top == selected.height;
  }

  bool still_authorized() const {
    return same_layout() && interactive_desktop();
  }

  bool start_device(IDXGIAdapter1 *adapter, IDXGIOutput *output) {
    ComPtr<IDXGIOutput1> output1;
    if (FAILED(output->QueryInterface(IID_PPV_ARGS(output1.GetAddressOf()))) ||
        FAILED(D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, nullptr,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0, D3D11_SDK_VERSION,
            device.GetAddressOf(), nullptr, context.GetAddressOf())) ||
        FAILED(output1->DuplicateOutput(device.Get(), duplication.GetAddressOf())))
      return false;
    DXGI_OUTDUPL_DESC desc{};
    duplication->GetDesc(&desc);
    switch (desc.Rotation) {
    case DXGI_MODE_ROTATION_IDENTITY: break;
    case DXGI_MODE_ROTATION_ROTATE90: rotation = libyuv::kRotate90; break;
    case DXGI_MODE_ROTATION_ROTATE180: rotation = libyuv::kRotate180; break;
    case DXGI_MODE_ROTATION_ROTATE270: rotation = libyuv::kRotate270; break;
    default: return false;
    }
    return true;
  }

  bool open(uint64_t requested) {
    const auto primary = MonitorFromPoint(POINT{0, 0}, MONITOR_DEFAULTTOPRIMARY);
    if (!interactive_desktop() ||
        FAILED(CreateDXGIFactory1(IID_PPV_ARGS(factory.GetAddressOf()))))
      return false;
    for (UINT i = 0;; ++i) {
      ComPtr<IDXGIAdapter1> adapter;
      if (FAILED(factory->EnumAdapters1(i, adapter.GetAddressOf())))
        return false;
      for (UINT j = 0;; ++j) {
        ComPtr<IDXGIOutput> output;
        HRESULT result = adapter->EnumOutputs(j, output.GetAddressOf());
        if (result == DXGI_ERROR_NOT_FOUND)
          break;
        if (FAILED(result))
          return false;
        DXGI_OUTPUT_DESC desc{};
        if (SUCCEEDED(output->GetDesc(&desc)) && desc.AttachedToDesktop &&
            (requested || desc.Monitor == primary) && describe_display(desc.Monitor, selected) &&
            (!requested || selected.id == requested)) {
          monitor = desc.Monitor;
          return start_device(adapter.Get(), output.Get()) && still_authorized();
        }
      }
    }
  }

  bool copy(IDXGIResource *resource) {
    ComPtr<ID3D11Texture2D> texture;
    if (!resource || FAILED(resource->QueryInterface(IID_PPV_ARGS(texture.GetAddressOf()))))
      return false;
    D3D11_TEXTURE2D_DESC desc{};
    texture->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM ||
        desc.Width < 2 || desc.Height < 2 || desc.Width > 16384 ||
        desc.Height > 16384 || desc.Width * desc.Height > 40000000u ||
        desc.SampleDesc.Count != 1 || desc.ArraySize != 1 || desc.MipLevels != 1)
      return false;

    if (!staging) {
      desc.Usage = D3D11_USAGE_STAGING;
      desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ | D3D11_CPU_ACCESS_WRITE;
      desc.BindFlags = desc.MiscFlags = 0;
      if (FAILED(device->CreateTexture2D(&desc, nullptr, staging.GetAddressOf())))
        return false;
    } else {
      D3D11_TEXTURE2D_DESC current{};
      staging->GetDesc(&current);
      if (current.Width != desc.Width || current.Height != desc.Height)
        return false;
    }
    context->CopyResource(staging.Get(), texture.Get());
    return true;
  }

  bool convert(iris::capture::PackedFrame &nv12) {
    D3D11_TEXTURE2D_DESC desc{};
    staging->GetDesc(&desc);
    const int w = static_cast<int>(desc.Width);
    const int h = static_cast<int>(desc.Height);
    const bool swap = rotation == libyuv::kRotate90 || rotation == libyuv::kRotate270;
    width = (swap ? h : w) & ~1;
    height = (swap ? w : h) & ~1;
    if (width != (selected.width & ~1) || height != (selected.height & ~1))
      return false;
    // Write into the storage retained by the latest slot, retries and the
    // encode queue. Recycling waits for the last reader on any thread.
    nv12 = output.acquire(width, height);
    if (!nv12)
      return false;
    if (rotation != libyuv::kRotate0)
      rotated.resize(static_cast<size_t>(w) * h * 4);

    D3D11_MAPPED_SUBRESOURCE pixels{};
    if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ_WRITE, 0, &pixels)))
      return false;
    auto *bgra = static_cast<unsigned char *>(pixels.pData);
    bool ok = bgra && pixels.RowPitch >= desc.Width * 4 && pixels.RowPitch <= INT_MAX;
    int pitch = static_cast<int>(pixels.RowPitch);
    if (ok && rotation != libyuv::kRotate0) {
      const int stride = (swap ? h : w) * 4;
      ok = libyuv::ARGBRotate(bgra, pitch, rotated.data(), stride, w, h, rotation) == 0;
      bgra = rotated.data();
      pitch = stride;
    }
    // Composite on the upright CPU copy. CopyResource overwrites the entire
    // staging image next frame, including the old cursor's footprint.
    if (ok)
      pointer.draw(bgra, width, height, pitch);
    // libyuv calls BGRA byte order ARGB on little-endian CPUs.
    ok = ok && libyuv::ARGBToNV12(bgra, pitch, nv12->YPlane(), width,
                                   nv12->UvPlane(), width, width, height) == 0;
    context->Unmap(staging.Get(), 0);
    return ok;
  }

  bool run(int fps) {
    const auto period = std::chrono::nanoseconds(1000000000LL / fps);
    while (!stopping.load()) {
      DXGI_OUTDUPL_FRAME_INFO info{};
      ComPtr<IDXGIResource> image;
      HRESULT result = duplication->AcquireNextFrame(50, &info, image.GetAddressOf());
      if (result == DXGI_ERROR_WAIT_TIMEOUT) {
        if (!still_authorized())
          return false;
        continue;
      }
      if (FAILED(result))
        return false;
      // Include GPU readback and conversion in the frame budget.
      const auto start = Clock::now();
      pointer.update(duplication.Get(), info);
      const bool copied = copy(image.Get());
      image.Reset();
      iris::capture::PackedFrame nv12;
      if (FAILED(duplication->ReleaseFrame()) || !copied || !convert(nv12))
        return false;
      if (!still_authorized())
        return false;
      if (stopping.load())
        break;
      output.emit(*nv12->Descriptor());
      timing.record(start);
      nv12.reset();
      std::this_thread::sleep_until(start + period);
    }
    return true;
  }
};
} // namespace

extern "C" int iris_capture_displays(IrisDisplay *output, int capacity) {
  if (!output || capacity <= 0)
    return 0;
  if (!interactive_desktop())
    return -1;
  DisplayList list{output, capacity};
  return EnumDisplayMonitors(nullptr, nullptr, enumerate, reinterpret_cast<LPARAM>(&list))
      ? list.used : 0;
}

extern "C" void *iris_capture_start(int fps, Callback frame, void *user) {
  IrisDisplay selected{};
  return iris_capture_start_on(fps, frame, user, 0, &selected);
}

static void *start_capture(int fps, iris::capture::Output output,
                           uint64_t requested, IrisDisplay *selected) {
  if ((!output.packed && !output.native) || fps < 1 || fps > 144 || !selected)
    return nullptr;
  try {
    auto capture = std::make_unique<Capture>();
    if (!capture->open(requested)) {
      if (!interactive_desktop())
        selected->primary = -1;
      return nullptr;
    }
    *selected = capture->selected;
    capture->output = output;
    capture->worker = std::thread([self = capture.get(), fps] {
      try {
        if (self->run(fps))
          return;
      } catch (...) {
        // Fail the session, including allocation failures during readback.
      }
      // ACCESS_LOST alone may be UAC or a desktop switch. Require independent
      // evidence of a layout change and an unlocked interactive desktop.
      const bool changed = (self->selected.id & 1) && !self->same_layout() &&
                           interactive_desktop();
      self->status.store(changed ? IRIS_CAPTURE_LAYOUT_CHANGED : -1);
    });
    return capture.release();
  } catch (...) {
    return nullptr;
  }
}

extern "C" void *iris_capture_start_on(
    int fps, Callback frame, void *user, uint64_t requested, IrisDisplay *selected) {
  return start_capture(fps, {frame, nullptr, user}, requested, selected);
}

extern "C" void *iris_capture_start_native_on(
    int fps, IrisNativeSample frame, void *user, uint64_t requested, IrisDisplay *selected) {
  return start_capture(fps, {nullptr, frame, user}, requested, selected);
}

extern "C" void iris_capture_timing(void *handle, IrisStageTiming *result) {
  if (handle && result)
    *result = static_cast<Capture *>(handle)->timing.snapshot();
}

extern "C" void iris_capture_stop(void *handle) {
  std::unique_ptr<Capture> capture(static_cast<Capture *>(handle));
  if (!capture)
    return;
  capture->stopping.store(true);
  capture->worker.join();
}

extern "C" int iris_capture_status(void *handle) {
  return handle ? static_cast<Capture *>(handle)->status.load() : -1;
}
#endif
