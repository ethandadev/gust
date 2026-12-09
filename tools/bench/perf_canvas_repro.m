// Reproduces the windowed-mode footprint spike from platform/macos/window/app.m presentOnCPU.
// Build: xcrun clang -fobjc-arc -O2 tools/bench/perf_canvas_repro.m -framework AppKit -o /tmp/canvas
// Run:   /tmp/canvas 0   (current: NSImage drawInRect in a layer-backed view)
//        /tmp/canvas 1   (proposed: layer.contents = CGImage)
//        /tmp/canvas 2   (NSCompositingOperationCopy; does not help)
// Prints physical footprint every 250 ms and the kernel lifetime maximum.
#import <AppKit/AppKit.h>
#include <libproc.h>
#include <sys/resource.h>

static int mode;
static NSData *pixelData(size_t w, size_t h) {
    NSMutableData *d = [NSMutableData dataWithLength:w * h * 4];
    uint8_t *p = d.mutableBytes;
    for (size_t i = 0; i < w * h; i++) { p[i*4]=0xf3; p[i*4+1]=0xf5; p[i*4+2]=0xef; p[i*4+3]=255; if ((i % 97) < 5) { p[i*4]=30; p[i*4+1]=40; p[i*4+2]=50; } }
    return d;
}
static CGImageRef makeImage(NSData *data, size_t w, size_t h) {
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)data);
    CGBitmapInfo format = kCGBitmapByteOrder32Little | (CGBitmapInfo)kCGImageAlphaPremultipliedFirst;
    CGImageRef image = CGImageCreate(w, h, 8, 32, w * 4, space, format, provider, NULL, false, kCGRenderingIntentDefault);
    CGDataProviderRelease(provider); CGColorSpaceRelease(space);
    return image;
}

@interface Canvas : NSView
@property NSImage *image;
@end
@implementation Canvas
- (BOOL)isFlipped { return YES; }
- (BOOL)isOpaque { return YES; }
- (void)drawRect:(NSRect)r {
    [NSColor.whiteColor setFill];
    NSRectFill(r);
    if (self.image) {
        NSRect frame = NSMakeRect(0, 0, self.image.size.width, self.image.size.height);
        NSCompositingOperation op = mode == 2 ? NSCompositingOperationCopy : NSCompositingOperationSourceOver;
        [self.image drawInRect:frame fromRect:NSZeroRect operation:op fraction:1.0 respectFlipped:YES hints:nil];
    }
}
@end

static double footprintMiB(uint64_t *maxOut) {
    struct rusage_info_v4 ru;
    proc_pid_rusage(getpid(), RUSAGE_INFO_V4, (rusage_info_t *)&ru);
    if (maxOut) *maxOut = ru.ri_lifetime_max_phys_footprint;
    return ru.ri_phys_footprint / 1048576.0;
}

int main(int argc, char **argv) {
    mode = atoi(argv[1]);   // 0 current (NSImage drawInRect SourceOver, wantsLayer), 1 layer.contents, 2 Copy op
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(100, 100, 920, 552)
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskResizable backing:NSBackingStoreBuffered defer:NO];
        Canvas *canvas = [[Canvas alloc] initWithFrame:NSMakeRect(0, 0, 920, 552)];
        canvas.wantsLayer = YES;
        window.contentView = canvas;
        [window makeKeyAndOrderFront:nil];
        [NSApp activateIgnoringOtherApps:YES];
        size_t w = 1840, h = 1104;
        NSData *data = pixelData(w, h);
        double base = footprintMiB(NULL);
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 300 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            CGImageRef cg = makeImage(data, w, h);
            if (mode == 1) {
                canvas.layer.contents = (__bridge id)cg;
                canvas.layer.contentsScale = 2;
            } else {
                canvas.image = [[NSImage alloc] initWithCGImage:cg size:NSMakeSize(w / 2.0, h / 2.0)];
                [canvas setNeedsDisplay:YES];
            }
            CGImageRelease(cg);
        });
        for (int i = 1; i <= 12; i++) {
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, i * 250 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                uint64_t max; double now = footprintMiB(&max);
                printf("t=%4dms footprint %6.1f MiB (lifetime max %6.1f)\n", i * 250, now, max / 1048576.0);
                if (i == 12) exit(0);
            });
        }
        printf("base %.1f MiB mode %d\n", base, mode);
        [NSApp run];
    }
}
