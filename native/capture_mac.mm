/*
 * IrisDesk macOS screen capture backend (ObjC++17, ARC, macOS 14+).
 *
 * Upstream frameworks:
 *   - ScreenCaptureKit (SCStream, SCShareableContent, SCContentFilter)
 *   - CoreGraphics (CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
 *     CGMainDisplayID, CGDisplayCopyDisplayMode, CGSessionCopyCurrentDictionary)
 *   - CoreMedia / CoreVideo (CMSampleBufferRef, CVPixelBufferRef NV12 420v)
 *
 * Required link flags (-fobjc-arc, -std=c++17, macOS 14.0+):
 *   -framework ScreenCaptureKit -framework CoreGraphics
 *   -framework CoreMedia -framework CoreVideo -framework Foundation
 */

#if !__has_feature(objc_arc)
#error "capture_mac.mm must be compiled with Objective-C ARC (-fobjc-arc)"
#endif

#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <dispatch/dispatch.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <limits>
#include <memory>
#include <mutex>
#include <utility>

#include "capture.h"
#include "display_identity.hpp"
#include "capture_pixel_buffer.hpp"
#include "capture_timing.hpp"

namespace iris_capture_mac {

struct API_AVAILABLE(macos(14.0)) MacCapture;

namespace {

using SteadyClock = std::chrono::steady_clock;

bool describe_display(CGDirectDisplayID display_id, IrisDisplay& result) {
    if (!CGDisplayIsActive(display_id) ||
        CGDisplayMirrorsDisplay(display_id) != kCGNullDirectDisplay) {
        return false;
    }
    CGDisplayModeRef mode = CGDisplayCopyDisplayMode(display_id);
    if (mode == nullptr) {
        return false;
    }
    const size_t pw = CGDisplayModeGetPixelWidth(mode);
    const size_t ph = CGDisplayModeGetPixelHeight(mode);
    CGDisplayModeRelease(mode);
    if (pw < 2 || ph < 2 ||
        pw > static_cast<size_t>(std::numeric_limits<int>::max()) ||
        ph > static_cast<size_t>(std::numeric_limits<int>::max())) {
        return false;
    }
    const CGRect bounds = CGDisplayBounds(display_id);
    if (CGRectIsEmpty(bounds) || bounds.size.width < 2 || bounds.size.height < 2) {
        return false;
    }
    // Quartz input uses logical display bounds, independently of Retina scaling.
    iris::display::Identity panel;
    panel.add(CGDisplayVendorNumber(display_id));
    panel.add(CGDisplayModelNumber(display_id));
    panel.add(CGDisplaySerialNumber(display_id));
    const uint64_t output = (panel.id() << 32) | display_id;
    result = {output, static_cast<int>(bounds.origin.x), static_cast<int>(bounds.origin.y),
              static_cast<int>(bounds.size.width), static_cast<int>(bounds.size.height),
              static_cast<int>(pw), static_cast<int>(ph), CGDisplayIsMain(display_id) ? 1 : 0};
    return true;
}

// Detects macOS screen lock or fast-user-switch away from the active console.
bool is_session_locked_or_off_console() {
    CFDictionaryRef dict = CGSessionCopyCurrentDictionary();
    if (dict == nullptr) {
        return true;
    }
    bool unavailable = false;
    CFTypeRef locked_val = CFDictionaryGetValue(dict, CFSTR("CGSSessionScreenIsLocked"));
    if (locked_val != nullptr &&
        CFGetTypeID(locked_val) == CFBooleanGetTypeID() &&
        CFBooleanGetValue(static_cast<CFBooleanRef>(locked_val))) {
        unavailable = true;
    }
    CFTypeRef on_console_val = CFDictionaryGetValue(dict, kCGSessionOnConsoleKey);
    if (on_console_val != nullptr &&
        CFGetTypeID(on_console_val) == CFBooleanGetTypeID() &&
        !CFBooleanGetValue(static_cast<CFBooleanRef>(on_console_val))) {
        unavailable = true;
    }
    CFRelease(dict);
    return unavailable;
}

} // namespace

} // namespace iris_capture_mac

API_AVAILABLE(macos(14.0))
@interface IrisSCStreamDelegate : NSObject <SCStreamOutput, SCStreamDelegate>
- (instancetype)initWithCapture:(iris_capture_mac::MacCapture*)capture;
- (void)detach;
@end

namespace iris_capture_mac {

struct API_AVAILABLE(macos(14.0)) MacCapture {
    iris::capture::Output output{};
    iris::capture::Timing timing;
    iris::capture::PixelBuffers pixels;

    IrisDisplay selected{};
    double expected_rotation = 0.0;

    int width = 0;
    int height = 0;

    std::chrono::nanoseconds frame_interval{0};
    std::chrono::nanoseconds pacing_jitter{0};

    // Accessed only on sample_queue once stream is active.
    bool ready = false;
    minirtc::NativeVideoFrameRef pending;
    bool sent_first_frame = false;
    SteadyClock::time_point next_emit_time{};

    std::atomic<bool> stopping{false};
    std::atomic<int> status{0};

    SCStream* stream = nil;
    IrisSCStreamDelegate* delegate = nil;
    dispatch_queue_t sample_queue = nil;

    bool check_display_unchanged() const {
        const auto id = static_cast<CGDirectDisplayID>(selected.id);
        IrisDisplay now{};
        return describe_display(id, now) && now.id == selected.id &&
               now.primary == selected.primary &&
               now.x == selected.x && now.y == selected.y &&
               now.width == selected.width && now.height == selected.height &&
               now.pixel_width == selected.pixel_width && now.pixel_height == selected.pixel_height &&
               std::fabs(CGDisplayRotation(id) - expected_rotation) < 0.01;
    }

    void fail_session() {
        status.store(-1, std::memory_order_release);
    }

    void stop_for_layout() {
        // Permission/lock failures are sticky, including a user stop racing
        // a mode set or a late sample callback.
        int healthy = 0;
        status.compare_exchange_strong(healthy, IRIS_CAPTURE_LAYOUT_CHANGED);
    }

    void publish(CVPixelBufferRef pb, SteadyClock::time_point now) {
        if (stopping.load(std::memory_order_acquire) ||
            status.load(std::memory_order_acquire) != 0) {
            return;
        }
        if (!pixels.deliver(output, pb, width, height)) {
            fail_session();
            return;
        }
        timing.record(now);
        next_emit_time = (sent_first_frame ? std::max(next_emit_time, now) : now) + frame_interval;
        sent_first_frame = true;
    }

    // Always invoked on sample_queue.
    void handle_sample_buffer(CMSampleBufferRef sample_buffer) {
        if (stopping.load(std::memory_order_acquire) ||
            status.load(std::memory_order_acquire) != 0) {
            return;
        }

        if (sample_buffer == nullptr ||
            !CMSampleBufferIsValid(sample_buffer) ||
            !CMSampleBufferDataIsReady(sample_buffer)) {
            return;
        }

        CFArrayRef raw_attachments = CMSampleBufferGetSampleAttachmentsArray(sample_buffer, false);
        if (raw_attachments == nullptr || CFArrayGetCount(raw_attachments) == 0) {
            return;
        }
        NSArray<NSDictionary*>* attachments = (__bridge NSArray<NSDictionary*>*)raw_attachments;
        NSDictionary* dict = attachments.firstObject;
        NSNumber* status_num = dict[SCStreamFrameInfoStatus];
        if (status_num == nil) {
            return;
        }

        const SCFrameStatus frame_status = static_cast<SCFrameStatus>(status_num.integerValue);
        if (frame_status == SCFrameStatusIdle ||
            frame_status == SCFrameStatusStarted ||
            frame_status == SCFrameStatusBlank) {
            return;
        }
        if (frame_status == SCFrameStatusSuspended || frame_status == SCFrameStatusStopped) {
            if (is_session_locked_or_off_console() || check_display_unchanged())
                fail_session();
            else
                stop_for_layout();
            return;
        }
        if (frame_status != SCFrameStatusComplete) {
            return;
        }

        const auto now = SteadyClock::now();
        if (ready && sent_first_frame) {
            if (now + pacing_jitter < next_emit_time) {
                return;
            }
        }

        if (is_session_locked_or_off_console()) {
            fail_session();
            return;
        }
        if (!check_display_unchanged()) {
            stop_for_layout();
            return;
        }

        CVPixelBufferRef pb = CMSampleBufferGetImageBuffer(sample_buffer);
        if (pb == nullptr) {
            return;
        }
        if (!ready) {
            // startCapture can still fail. Hold just the newest surface until
            // success, and never call into Rust from a failed start.
            const auto descriptor = minirtc::DescribePixelBuffer(pb);
            pending = minirtc::NativeVideoFrameRef(&descriptor);
            if (!pending) {
                fail_session();
            }
            return;
        }
        publish(pb, now);
    }
};

} // namespace iris_capture_mac

@implementation IrisSCStreamDelegate {
    std::mutex _mu;
    iris_capture_mac::MacCapture* _capture;
}

- (instancetype)initWithCapture:(iris_capture_mac::MacCapture*)capture {
    self = [super init];
    if (self != nil) {
        _capture = capture;
    }
    return self;
}

- (void)detach {
    std::lock_guard<std::mutex> lock(_mu);
    _capture = nullptr;
}

- (void)stream:(SCStream*)stream
    didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
                   ofType:(SCStreamOutputType)type {
    (void)stream;
    if (type != SCStreamOutputTypeScreen) {
        return;
    }
    iris_capture_mac::MacCapture* cap = nullptr;
    {
        std::lock_guard<std::mutex> lock(_mu);
        cap = _capture;
    }
    if (cap == nullptr) {
        return;
    }
    @autoreleasepool {
        // Safe without holding _mu: cap is never destroyed until sample_queue is drained.
        cap->handle_sample_buffer(sampleBuffer);
    }
}

- (void)stream:(SCStream*)stream didStopWithError:(NSError*)error {
    (void)stream;
    std::lock_guard<std::mutex> lock(_mu);
    if (_capture != nullptr && !_capture->stopping.load(std::memory_order_acquire)) {
        if (error.code == SCStreamErrorUserStopped || error.code == SCStreamErrorUserDeclined ||
            iris_capture_mac::is_session_locked_or_off_console() || _capture->check_display_unchanged())
            _capture->fail_session();
        else
            _capture->stop_for_layout();
    }
}

@end

extern "C" {

int iris_capture_displays(IrisDisplay* output, int capacity) {
    if (!CGPreflightScreenCaptureAccess() ||
        iris_capture_mac::is_session_locked_or_off_console()) {
        return -1;
    }
    CGDirectDisplayID ids[32];
    uint32_t count = 0;
    if (!output || capacity <= 0 || CGGetActiveDisplayList(32, ids, &count) != kCGErrorSuccess) {
        return 0;
    }
    int used = 0;
    for (uint32_t i = 0; i < count && used < capacity; ++i) {
        if (iris_capture_mac::describe_display(ids[i], output[used])) {
            ++used;
        }
    }
    return used;
}

void* iris_capture_start(int fps, iris::capture::PackedSample frame, void* user) {
    IrisDisplay selected{};
    return iris_capture_start_on(fps, frame, user, 0, &selected);
}

static void* start_capture(int fps, iris::capture::Output output,
                           uint64_t requested, IrisDisplay* selected) {
    if (fps <= 0 || (!output.packed && !output.native) || !selected) {
        return nullptr;
    }

    if (@available(macOS 14.0, *)) {
        @autoreleasepool {
            // Preflight Screen Recording permission; explicitly request only on start.
            if (!CGPreflightScreenCaptureAccess()) {
                if (requested || !CGRequestScreenCaptureAccess() || !CGPreflightScreenCaptureAccess()) {
                    selected->primary = -1;
                    return nullptr;
                }
            }

            if (iris_capture_mac::is_session_locked_or_off_console()) {
                selected->primary = -1;
                return nullptr;
            }

            const auto display_id = requested ? static_cast<CGDirectDisplayID>(requested)
                                               : CGMainDisplayID();
            if (!iris_capture_mac::describe_display(display_id, *selected) ||
                (requested && requested != selected->id)) {
                return nullptr;
            }
            const size_t phys_w = selected->pixel_width;
            const size_t phys_h = selected->pixel_height;
            const double rotation = CGDisplayRotation(display_id);

            const int even_w = static_cast<int>(phys_w & ~static_cast<size_t>(1));
            const int even_h = static_cast<int>(phys_h & ~static_cast<size_t>(1));
            if (even_w < 2 || even_h < 2 || even_w > 16384 || even_h > 16384 ||
                even_w * even_h > 40000000) {
                return nullptr;
            }

            // Fetch shareable displays synchronously with bounded wait.
            dispatch_semaphore_t content_sem = dispatch_semaphore_create(0);
            __block SCShareableContent* shareable_content = nil;
            __block NSError* content_error = nil;
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                                       onScreenWindowsOnly:YES
                                                         completionHandler:^(SCShareableContent* _Nullable content,
                                                                             NSError* _Nullable error) {
                                                             shareable_content = content;
                                                             content_error = error;
                                                             dispatch_semaphore_signal(content_sem);
                                                         }];
            if (dispatch_semaphore_wait(
                    content_sem, dispatch_time(DISPATCH_TIME_NOW, 10LL * NSEC_PER_SEC)) != 0) {
                return nullptr;
            }
            if (content_error != nil || shareable_content == nil) {
                if (content_error.code == SCStreamErrorUserDeclined ||
                    content_error.code == SCStreamErrorUserStopped)
                    selected->primary = -1;
                return nullptr;
            }

            SCDisplay* sc_display = nil;
            for (SCDisplay* display in shareable_content.displays) {
                if (display.displayID == display_id) {
                    sc_display = display;
                    break;
                }
            }
            if (sc_display == nil) {
                return nullptr;
            }

            std::unique_ptr<iris_capture_mac::MacCapture> ctx;
            try {
                ctx = std::make_unique<iris_capture_mac::MacCapture>();
            } catch (...) {
                return nullptr;
            }

            ctx->output = output;
            ctx->selected = *selected;
            ctx->expected_rotation = rotation;
            ctx->width = even_w;
            ctx->height = even_h;

            const int64_t interval_ns =
                std::max<int64_t>(1, 1000000000LL / static_cast<int64_t>(fps));
            ctx->frame_interval = std::chrono::nanoseconds(interval_ns);
            ctx->pacing_jitter = std::min(
                std::chrono::nanoseconds(2000000LL),
                ctx->frame_interval / 4);

            dispatch_queue_attr_t q_attr = dispatch_queue_attr_make_with_qos_class(
                DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0);
            ctx->sample_queue = dispatch_queue_create("com.irisdesk.capture.mac.sample", q_attr);
            if (ctx->sample_queue == nil) {
                return nullptr;
            }

            SCContentFilter* filter = [[SCContentFilter alloc] initWithDisplay:sc_display
                                                              excludingWindows:@[]];
            if (filter == nil) {
                return nullptr;
            }

            SCStreamConfiguration* config = [[SCStreamConfiguration alloc] init];
            if (config == nil) {
                return nullptr;
            }
            config.width = static_cast<size_t>(even_w);
            config.height = static_cast<size_t>(even_h);
            config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
            config.colorSpaceName = kCGColorSpaceSRGB;
            config.colorMatrix = kCVImageBufferYCbCrMatrix_ITU_R_601_4;
            config.minimumFrameInterval = CMTimeMake(1, static_cast<int32_t>(fps));
            config.showsCursor = YES;
            config.capturesAudio = NO;
            // Allow for a retained refresh, the latest sample and in-flight
            // encoding while ScreenCaptureKit produces the next surface.
            config.queueDepth = output.native ? iris::capture::PixelBuffers::queue_depth : 3;
            config.scalesToFit = NO;

            // If physical display has an odd dimension, crop 1 physical pixel instead of scaling.
            if ((static_cast<size_t>(even_w) != phys_w || static_cast<size_t>(even_h) != phys_h) &&
                sc_display.width > 0 && sc_display.height > 0) {
                const double scale_x = static_cast<double>(phys_w) / static_cast<double>(sc_display.width);
                const double scale_y = static_cast<double>(phys_h) / static_cast<double>(sc_display.height);
                config.sourceRect = CGRectMake(
                    0.0,
                    0.0,
                    static_cast<double>(even_w) / scale_x,
                    static_cast<double>(even_h) / scale_y);
            }

            ctx->delegate = [[IrisSCStreamDelegate alloc] initWithCapture:ctx.get()];
            if (ctx->delegate == nil) {
                return nullptr;
            }

            ctx->stream = [[SCStream alloc] initWithFilter:filter
                                             configuration:config
                                                  delegate:ctx->delegate];
            if (ctx->stream == nil) {
                [ctx->delegate detach];
                return nullptr;
            }

            NSError* add_error = nil;
            if (![ctx->stream addStreamOutput:ctx->delegate
                                         type:SCStreamOutputTypeScreen
                           sampleHandlerQueue:ctx->sample_queue
                                        error:&add_error]) {
                [ctx->delegate detach];
                return nullptr;
            }

            dispatch_semaphore_t start_sem = dispatch_semaphore_create(0);
            __block NSError* start_error = nil;
            [ctx->stream startCaptureWithCompletionHandler:^(NSError* _Nullable error) {
                start_error = error;
                dispatch_semaphore_signal(start_sem);
            }];

            const long wait_rc = dispatch_semaphore_wait(
                start_sem, dispatch_time(DISPATCH_TIME_NOW, 10LL * NSEC_PER_SEC));
            if (wait_rc != 0 || start_error != nil) {
                if (wait_rc == 0 && (start_error.code == SCStreamErrorUserDeclined ||
                                     start_error.code == SCStreamErrorUserStopped))
                    selected->primary = -1;
                ctx->stopping.store(true, std::memory_order_release);
                if (wait_rc != 0) {
                    dispatch_semaphore_t cancel_sem = dispatch_semaphore_create(0);
                    [ctx->stream stopCaptureWithCompletionHandler:^(NSError* _Nullable) {
                        dispatch_semaphore_signal(cancel_sem);
                    }];
                    dispatch_semaphore_wait(
                        cancel_sem, dispatch_time(DISPATCH_TIME_NOW, 2LL * NSEC_PER_SEC));
                }
                [ctx->stream removeStreamOutput:ctx->delegate
                                           type:SCStreamOutputTypeScreen
                                          error:nil];
                [ctx->delegate detach];
                dispatch_sync(ctx->sample_queue, ^{});
                return nullptr;
            }

            iris_capture_mac::MacCapture* raw = ctx.release();
            dispatch_async(raw->sample_queue, ^{
                @autoreleasepool {
                    raw->ready = true;
                    auto first = std::move(raw->pending);
                    if (first && !raw->stopping.load(std::memory_order_acquire) &&
                        raw->status.load(std::memory_order_acquire) == 0) {
                        const auto now = iris_capture_mac::SteadyClock::now();
                        if (!raw->check_display_unchanged() ||
                            iris_capture_mac::is_session_locked_or_off_console()) {
                            raw->fail_session();
                            return;
                        }
                        auto pb = static_cast<CVPixelBufferRef>(first.Get()->payload.cv_pixel_buffer);
                        raw->publish(pb, now);
                    }
                }
            });

            return raw;
        }
    }

    return nullptr;
}

void* iris_capture_start_on(int fps, iris::capture::PackedSample frame, void* user,
                            uint64_t requested, IrisDisplay* selected) {
    return start_capture(fps, {frame, nullptr, user}, requested, selected);
}

void* iris_capture_start_native_on(int fps, IrisNativeSample frame, void* user,
                                   uint64_t requested, IrisDisplay* selected) {
    return start_capture(fps, {nullptr, frame, user}, requested, selected);
}

void iris_capture_timing(void* handle, IrisStageTiming* result) {
    if (@available(macOS 14.0, *)) {
        if (handle && result) {
            *result = static_cast<iris_capture_mac::MacCapture*>(handle)->timing.snapshot();
        }
    }
}

void iris_capture_stop(void* handle) {
    if (handle == nullptr) {
        return;
    }

    if (@available(macOS 14.0, *)) {
        @autoreleasepool {
            auto* ctx = static_cast<iris_capture_mac::MacCapture*>(handle);
            ctx->stopping.store(true, std::memory_order_release);

            if (ctx->stream != nil) {
                dispatch_semaphore_t stop_sem = dispatch_semaphore_create(0);
                [ctx->stream stopCaptureWithCompletionHandler:^(NSError* _Nullable) {
                    dispatch_semaphore_signal(stop_sem);
                }];
                dispatch_semaphore_wait(
                    stop_sem, dispatch_time(DISPATCH_TIME_NOW, 5LL * NSEC_PER_SEC));

                if (ctx->delegate != nil) {
                    [ctx->stream removeStreamOutput:ctx->delegate
                                               type:SCStreamOutputTypeScreen
                                              error:nil];
                }
            }

            if (ctx->delegate != nil) {
                [ctx->delegate detach];
            }

            // Drain any in-flight sample callback synchronously before destroying ctx.
            if (ctx->sample_queue != nil) {
                dispatch_sync(ctx->sample_queue, ^{});
            }

            ctx->stream = nil;
            ctx->delegate = nil;
            ctx->sample_queue = nil;
            delete ctx;
        }
    }
}

int iris_capture_status(void* handle) {
    if (handle == nullptr) {
        return -1;
    }

    if (@available(macOS 14.0, *)) {
        @autoreleasepool {
            auto* ctx = static_cast<iris_capture_mac::MacCapture*>(handle);
            if (!CGPreflightScreenCaptureAccess() ||
                iris_capture_mac::is_session_locked_or_off_console()) {
                ctx->fail_session();
                return -1;
            }
            // SCStream can stop before its next sample on a mode change.
            if (!ctx->check_display_unchanged()) {
                ctx->stop_for_layout();
            }
            return ctx->status.load(std::memory_order_acquire);
        }
    }

    return -1;
}

} // extern "C"
