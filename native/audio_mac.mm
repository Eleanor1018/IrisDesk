#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <Foundation/Foundation.h>

#include "audio.hpp"
#include <cmath>

using namespace iris::audio;

// The system can call completion blocks long after a session ends. They
// retain this tap, never the session, Rust pointers or Opus encoder.
@interface IrisSystemTap : NSObject <SCStreamOutput, SCStreamDelegate> {
@public
    std::shared_ptr<Samples> samples;
    SCStream* stream;
}
- (void)start;
- (void)stop;
@end

@implementation IrisSystemTap
- (void)start {
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES
                                              onScreenWindowsOnly:YES
                                                completionHandler:^(SCShareableContent* content, NSError* error) {
        @synchronized(self) {
            if (self->samples->stopped) return;
            SCDisplay* display = content.displays.firstObject;
            if (error || !display) {
                self->samples->stopped = true;
                return;
            }
            SCContentFilter* filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
            SCStreamConfiguration* config = [SCStreamConfiguration new];
            config.capturesAudio = YES;
            config.excludesCurrentProcessAudio = YES;
            config.channelCount = 1;
            config.sampleRate = rate;
            config.width = 16;
            config.height = 16;
            config.showsCursor = NO;
            config.minimumFrameInterval = CMTimeMake(1, 1);
            SCStream* tap = [[SCStream alloc] initWithFilter:filter configuration:config delegate:self];
            auto queue = dispatch_queue_create("iris.system-audio", DISPATCH_QUEUE_SERIAL);
            // SCK still delivers screen ticks in audio-only sessions. Consume
            // the ticks without touching their buffers, as OBS does.
            if (![tap addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:nil] ||
                ![tap addStreamOutput:self type:SCStreamOutputTypeAudio sampleHandlerQueue:queue error:nil]) {
                self->samples->stopped = true;
                return;
            }
            self->stream = tap;
            [tap startCaptureWithCompletionHandler:^(NSError* failure) {
                @synchronized(self) {
                    if (failure) self->samples->stopped = true;
                    else if (self->samples->stopped) [tap stopCaptureWithCompletionHandler:nil];
                    else self->samples->ready = true;
                }
            }];
        }
    }];
}

- (void)stop {
    @synchronized(self) {
        samples->stopped = true;
        if (samples->ready) [stream stopCaptureWithCompletionHandler:nil];
        stream = nil;
    }
}

- (void)stream:(SCStream*)sender didStopWithError:(NSError*)error {
    samples->stopped = true;
}

- (void)stream:(SCStream*)sender didOutputSampleBuffer:(CMSampleBufferRef)sample
         ofType:(SCStreamOutputType)type {
    if (samples->stopped || type != SCStreamOutputTypeAudio || !CMSampleBufferDataIsReady(sample)) return;
    auto format = CMSampleBufferGetFormatDescription(sample);
    auto* desc = format ? CMAudioFormatDescriptionGetStreamBasicDescription(format) : nullptr;
    if (!desc || desc->mFormatID != kAudioFormatLinearPCM || desc->mBitsPerChannel != 32 ||
        !(desc->mFormatFlags & kAudioFormatFlagIsFloat) || desc->mSampleRate != rate ||
        desc->mChannelsPerFrame != 1 || desc->mBytesPerFrame != sizeof(float)) {
        samples->stopped = true;
        return;
    }

    AudioBufferList list{};
    CMBlockBufferRef block = nullptr;
    if (CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sample, nullptr, &list, sizeof list, nullptr, nullptr,
            kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment, &block) != noErr) {
        samples->stopped = true;
        return;
    }
    const auto& buffer = list.mBuffers[0];
    auto* src = static_cast<const float*>(buffer.mData);
    size_t count = buffer.mDataByteSize / sizeof(float);
    int16_t pcm[frame];
    for (size_t start = 0; src && start < count; start += frame) {
        auto n = std::min<size_t>(count - start, frame);
        for (size_t i = 0; i < n; ++i) {
            float value = src[start + i];
            pcm[i] = std::isfinite(value)
                ? static_cast<int16_t>(std::clamp(value, -1.f, 1.f) * 32767.f) : 0;
        }
        samples->write(pcm, n);
    }
    if (block) CFRelease(block);
}
@end

namespace iris::audio {
namespace {
struct MacSource final : Source {
    IrisSystemTap* tap = [IrisSystemTap new];
    ~MacSource() override {
        @autoreleasepool { [tap stop]; }
    }
};
}

std::unique_ptr<Source> Source::open() {
    @autoreleasepool {
        if (!CGPreflightScreenCaptureAccess()) return nullptr;
        auto source = std::make_unique<MacSource>();
        if (!source->tap) return nullptr;
        source->tap->samples = source->samples;
        [source->tap start];
        return source;
    }
}
} // namespace iris::audio
