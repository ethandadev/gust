#import "metal.h"

#import <Metal/Metal.h>
#import <QuartzCore/CATransaction.h>

#include <math.h>
#include <stdatomic.h>

static const NSUInteger maxTextureDimension = 16384;
static const NSUInteger maxTexturePixels = 16u * 1024u * 1024u;
static const NSUInteger bufferAllocationStep = 256u * 1024u;

static void traceMetal(NSString *message) {
    if ([NSProcessInfo.processInfo.environment[@"GUST_TIMING"] isEqualToString:@"1"]) {
        fprintf(stderr, "GUST_METAL %s\n", message.UTF8String);
    }
}

@interface GustMetalFrame : NSObject
@property(nonatomic) NSData *bytes;
@property(nonatomic) NSUInteger width;
@property(nonatomic) NSUInteger height;
@property(nonatomic) uint64_t generation;
@property(nonatomic, copy, nullable) GustMetalCompletion completion;
- (void)finishAtTime:(CFTimeInterval)time;
@end

@implementation GustMetalFrame

- (void)finishAtTime:(CFTimeInterval)time {
    dispatch_async(dispatch_get_main_queue(), ^{
        GustMetalCompletion completion = self.completion;
        self.completion = nil;
        if (completion) {
            completion(time > 0, time);
        }
    });
}

@end

@implementation GustMetalPresenter {
    id<MTLDevice> _device;
    id<MTLCommandQueue> _commands;
    dispatch_queue_t _submissionQueue;

    // Main thread owns the window-facing state and the one pending frame.
    GustMetalFrame *_pending;
    BOOL _inFlight;
    _Atomic uint64_t _latest;

    // Only the submission queue accesses the buffer, after the previous GPU copy ends.
    id<MTLBuffer> _buffer;
}

- (nullable instancetype)init {
    self = [super init];
    if (!self) {
        return nil;
    }

    _device = MTLCreateSystemDefaultDevice();
    _commands = [_device newCommandQueue];
    CGColorSpaceRef colorSpace = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (!_commands || !colorSpace) {
        if (colorSpace) {
            CGColorSpaceRelease(colorSpace);
        }
        traceMetal(@"device or command queue unavailable");
        return nil;
    }

    _layer = [CAMetalLayer layer];
    _layer.device = _device;
    // Blitting preserves the sRGB byte values. Core Animation uses the assigned
    // color space to convert them for the display.
    _layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
    _layer.colorspace = colorSpace;
    _layer.framebufferOnly = NO;
    _layer.opaque = NO;
    _layer.allowsNextDrawableTimeout = YES;
    CGColorSpaceRelease(colorSpace);

    _submissionQueue = dispatch_queue_create("dev.gust.browser.metal", DISPATCH_QUEUE_SERIAL);
    atomic_init(&_latest, 0);
    return self;
}

- (BOOL)presentBGRA:(NSData *)bytes
              width:(NSUInteger)width
             height:(NSUInteger)height
              scale:(CGFloat)scale
         completion:(GustMetalCompletion)completion {
    if (!NSThread.isMainThread || !bytes || !completion || width == 0 || height == 0
        || width > maxTextureDimension || height > maxTextureDimension
        || width * height > maxTexturePixels || bytes.length != width * height * 4
        || !isfinite(scale) || scale <= 0) {
        return NO;
    }

    GustMetalFrame *request = [[GustMetalFrame alloc] init];
    request.bytes = bytes;
    request.width = width;
    request.height = height;
    request.completion = completion;
    request.generation = atomic_fetch_add_explicit(&_latest, 1, memory_order_relaxed) + 1;

    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.layer.contentsScale = scale;
    self.layer.drawableSize = CGSizeMake(width, height);
    [CATransaction commit];

    [_pending finishAtTime:0];
    _pending.bytes = nil;
    _pending = request;
    [self submitPendingFrame];
    return YES;
}

- (void)submitPendingFrame {
    if (_inFlight || !_pending) {
        return;
    }
    GustMetalFrame *request = _pending;
    _pending = nil;
    _inFlight = YES;
    dispatch_async(_submissionQueue, ^{
        [self encodeFrame:request];
    });
}

- (void)copyFinished {
    dispatch_async(dispatch_get_main_queue(), ^{
        self->_inFlight = NO;
        [self submitPendingFrame];
    });
}

- (void)encodeFrame:(GustMetalFrame *)request {
    @autoreleasepool {
        if (request.generation != atomic_load_explicit(&_latest, memory_order_relaxed)) {
            request.bytes = nil;
            [request finishAtTime:0];
            [self copyFinished];
            return;
        }

        NSUInteger length = request.bytes.length;
        NSUInteger rounded = (length + bufferAllocationStep - 1) & ~(bufferAllocationStep - 1);
        if (_buffer.length < length || _buffer.length > 4 * rounded) {
            _buffer = [_device newBufferWithLength:rounded
                                          options:MTLResourceStorageModeShared | MTLResourceCPUCacheModeWriteCombined];
        }
        if (!_buffer) {
            traceMetal(@"upload buffer unavailable");
            request.bytes = nil;
            [request finishAtTime:0];
            [self copyFinished];
            return;
        }

        memcpy(_buffer.contents, request.bytes.bytes, length);
        request.bytes = nil;
        id<CAMetalDrawable> drawable = [self.layer nextDrawable];
        if (!drawable || drawable.texture.width != request.width
            || drawable.texture.height != request.height
            || request.generation != atomic_load_explicit(&_latest, memory_order_relaxed)) {
            traceMetal(drawable ? [NSString stringWithFormat:@"drawable %lux%lu for %lux%lu",
                (unsigned long)drawable.texture.width, (unsigned long)drawable.texture.height,
                (unsigned long)request.width, (unsigned long)request.height] : @"drawable unavailable");
            [request finishAtTime:0];
            [self copyFinished];
            return;
        }

        id<MTLCommandBuffer> command = [_commands commandBuffer];
        id<MTLBlitCommandEncoder> copy = [command blitCommandEncoder];
        if (!copy) {
            traceMetal(@"blit encoder unavailable");
            [request finishAtTime:0];
            [self copyFinished];
            return;
        }
        [copy copyFromBuffer:_buffer sourceOffset:0 sourceBytesPerRow:request.width * 4
           sourceBytesPerImage:0 sourceSize:MTLSizeMake(request.width, request.height, 1)
           toTexture:drawable.texture destinationSlice:0 destinationLevel:0
           destinationOrigin:MTLOriginMake(0, 0, 0)];
        [copy endEncoding];

        [drawable addPresentedHandler:^(id<MTLDrawable> presented) {
            if (presented.presentedTime == 0) {
                traceMetal(@"drawable was not presented");
            }
            [request finishAtTime:presented.presentedTime];
        }];
        [command addCompletedHandler:^(id<MTLCommandBuffer> completed) {
            if (completed.status != MTLCommandBufferStatusCompleted) {
                traceMetal(completed.error.localizedDescription ?: @"command buffer failed");
                [request finishAtTime:0];
            }
            [self copyFinished];
        }];
        [command presentDrawable:drawable];
        [command commit];

        // Occluded or detached layers can finish GPU work without a display callback.
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            [request finishAtTime:0];
        });
    }
}

@end
