#import <AVKit/AVKit.h>
#import <QuartzCore/CABase.h>
#include <sys/stat.h>

@interface GustMSEVerifier : GustBrowser
@property(copy) NSString *verificationError;
@property(copy) NSString *lastTitle;
@property BOOL requestedPlayback;
@end

@implementation GustMSEVerifier

- (void)render:(uint64_t)ticket {
    GustTab *tab = self.activeTab;
    NSXPCConnection *connection = [self rendererForTab:tab];
    __weak GustMSEVerifier *weakSelf = self;
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            weakSelf.verificationError = error.localizedDescription;
        });
    }];
    [remote renderHTML:tab.page.body documentID:tab.navigation documentURL:tab.page.url csp:tab.page.csp cookies:@"" scriptsAllowed:YES stylesAllowed:YES
        resources:@[] width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)timing;
            dispatch_async(dispatch_get_main_queue(), ^{
                GustMSEVerifier *verifier = weakSelf;
                if (!verifier || verifier.renderTicket != ticket || verifier.renderer != connection) return;
                if (error || data.length != 200 * 100 * 4) {
                    verifier.verificationError = error ?: @"Invalid MediaSource probe frame";
                    return;
                }
                verifier.lastTitle = title;
                if ([title isEqualToString:@"Media error"] || [title hasPrefix:@"MediaSource error: "]) {
                    verifier.verificationError = title;
                    return;
                }
                verifier.canvas.links = links;
                if (verifier.requestedPlayback || ![title isEqualToString:@"MediaSource ended"]) return;
                for (NSArray *entry in links) {
                    if (NSIsEmptyRect(inlineVideoRect(entry))) continue;
                    NSArray *metadata = entry[4];
                    if (![metadata isKindOfClass:NSArray.class] || metadata.count != 4 ||
                        ![metadata[1] isKindOfClass:NSString.class] ||
                        ![metadata[1] hasPrefix:@"gust-media:"]) continue;
                    verifier.requestedPlayback = YES;
                    [verifier playInlineVideo:entry];
                    return;
                }
                verifier.verificationError = @"Completed MediaSource did not produce a playable video";
            });
        }];
}

@end

static NSData *mseProbeFixture(const char *path) {
    const NSUInteger maxBytes = 60 * 1024;
    int descriptor = open(path, O_RDONLY | O_CLOEXEC | O_NONBLOCK);
    if (descriptor < 0) return nil;
    NSFileHandle *file = [[NSFileHandle alloc] initWithFileDescriptor:descriptor closeOnDealloc:YES];
    struct stat info;
    if (fstat(descriptor, &info) != 0 || !S_ISREG(info.st_mode) ||
        info.st_size <= 0 || (uint64_t)info.st_size > maxBytes) return nil;
    NSData *bytes = [file readDataUpToLength:maxBytes + 1 error:NULL];
    return bytes.length == (uint64_t)info.st_size ? bytes : nil;
}

static NSData *mseProbeHTML(NSData *fixture) {
    NSMutableString *html = [NSMutableString stringWithString:
        @"<!doctype html><title>Waiting for MediaSource</title>"
         "<video id='video' width='160' height='90' muted></video><script>const chunks = ["];
    const uint8_t *bytes = fixture.bytes;
    const NSUInteger chunkSize = 2048;
    for (NSUInteger offset = 0; offset < fixture.length; offset += chunkSize) {
        if (offset) [html appendString:@","];
        [html appendString:@"["];
        NSUInteger count = MIN(chunkSize, fixture.length - offset);
        for (NSUInteger index = 0; index < count; index++) {
            [html appendFormat:@"%s%u", index ? "," : "", (unsigned)bytes[offset + index]];
        }
        [html appendString:@"]"];
    }
    [html appendString:
        @"];"
         "const title = document.querySelector('title');"
         "const video = document.getElementById('video');"
         "const source = new MediaSource();"
         "let playing = false;"
         "video.addEventListener('playing', () => { playing = true; });"
         "video.addEventListener('timeupdate', () => {"
         "  if (playing && video.currentTime > 0.1) title.textContent = 'Media playing';"
         "});"
         "video.addEventListener('error', () => { title.textContent = 'Media error'; });"
         "source.onsourceended = () => { title.textContent = 'MediaSource ended'; };"
         "source.onsourceopen = () => {"
         "  const buffer = source.addSourceBuffer('video/mp4');"
         "  let next = 0;"
         "  const append = () => {"
         "    try {"
         "      if (next === chunks.length) { source.endOfStream(); return; }"
         "      buffer.appendBuffer(new Uint8Array(chunks[next]));"
         "      next += 1;"
         "    } catch (error) { title.textContent = 'MediaSource error: ' + error.message; }"
         "  };"
         "  buffer.onupdateend = append;"
         "  append();"
         "};"
         "video.src = URL.createObjectURL(source);"
         "</script>"];
    return [html dataUsingEncoding:NSUTF8StringEncoding];
}

int gust_verify_mse(const char *inputPath) {
    @autoreleasepool {
        NSData *fixture = mseProbeFixture(inputPath);
        if (!fixture) {
            fprintf(stderr, "Provide a readable, nonempty fragmented MP4 file up to 60 KiB.\n");
            return 1;
        }
        [NSApplication sharedApplication];

        GustMSEVerifier *verifier = [[GustMSEVerifier alloc] init];
        GustTab *tab = [[GustTab alloc] init];
        tab.navigation = 1;
        tab.page = [[GustPage alloc] init];
        tab.page.url = @"https://example.invalid/";
        tab.page.body = mseProbeHTML(fixture);
        verifier.activeTab = tab;
        verifier.navigation = tab.navigation;
        verifier.page = tab.page;
        verifier.canvas = [[GustCanvas alloc] initWithFrame:NSMakeRect(0, 0, 200, 100)];

        [verifier render:++verifier.renderTicket];
        AVPlayerItemVideoOutput *output = nil;
        BOOL decoded = NO;
        BOOL playing = NO;
        uint64_t deadline = nowNS() + 20 * NSEC_PER_SEC;
        while (!verifier.verificationError && nowNS() < deadline) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.02, false);
            if (!output && verifier.inlineVideo) {
                AVPlayerView *view = (AVPlayerView *)verifier.inlineVideo.subviews.firstObject;
                if ([view isKindOfClass:AVPlayerView.class] && view.player.currentItem) {
                    output = [[AVPlayerItemVideoOutput alloc] initWithPixelBufferAttributes:
                        @{(__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)}];
                    [view.player.currentItem addOutput:output];
                }
            }
            if (output && !decoded) {
                CMTime time = [output itemTimeForHostTime:CACurrentMediaTime()];
                if ([output hasNewPixelBufferForItemTime:time]) {
                    CVPixelBufferRef frame = [output copyPixelBufferForItemTime:time itemTimeForDisplay:NULL];
                    if (frame) {
                        decoded = CVPixelBufferGetWidth(frame) > 0 && CVPixelBufferGetHeight(frame) > 0;
                        CVPixelBufferRelease(frame);
                    }
                }
            }
            playing = [verifier.lastTitle isEqualToString:@"Media playing"];
            if (decoded && playing) break;
        }

        [verifier discardRenderer:verifier.renderer tab:tab];
        if (!playing || !decoded) {
            NSString *reason = verifier.verificationError ?: [NSString stringWithFormat:
                @"Timed out (page title: %@, decoded frame: %@).",
                verifier.lastTitle ?: @"unavailable", decoded ? @"yes" : @"no"];
            fprintf(stderr, "MediaSource playback failed. %s\n", reason.UTF8String);
            return 1;
        }
        fprintf(stderr, "MediaSource playback verified through renderer XPC with advancing time and a decoded frame.\n");
        return 0;
    }
}
