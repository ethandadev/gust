#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <QuartzCore/CATransaction.h>
#import "metal.h"

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <stdint.h>
#include <stdbool.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static NSString *const rendererService = @"dev.gust.browser.renderer";
static const NSUInteger maxHTMLBytes = 8u * 1024u * 1024u;
static const NSUInteger maxPixelCount = 16u * 1024u * 1024u;

extern void gust_rust_load(const char *url, void *context);
extern void *gust_rust_open_document(const uint8_t *body, size_t len, bool scriptsAllowed,
                                    void *context);
extern void gust_rust_close_document(void *document);
extern bool gust_rust_click_document(void *document, size_t node, bool trusted);
extern bool gust_rust_might_request_scripts(const uint8_t *body, size_t len);
extern void gust_rust_collect_scripts(const void *document, void *context);
extern void gust_rust_fetch_script(const char *documentURL, const uint8_t *src, size_t len, void *context);
extern void gust_rust_provide_script(void *document, size_t slot, const uint8_t *source, size_t len);
extern void gust_rust_paint_document(void *document, uint32_t width, uint32_t height,
                                    double scale, double scrollY, bool reportInitial, void *context);
extern void gust_drop_pixels(uint8_t *pixels, size_t len);
extern void gust_rust_warm_up(void);

@protocol GustRenderer
- (void)prepareHTML:(NSData *)body documentID:(uint64_t)documentID
              reply:(void (^)(NSArray *, NSString *))reply;
- (void)renderHTML:(NSData *)body
        documentID:(uint64_t)documentID
    scriptsAllowed:(BOOL)scriptsAllowed
    resourceScripts:(NSArray *)resourceScripts
             width:(uint32_t)width
            height:(uint32_t)height
             scale:(double)scale
           scrollY:(double)scrollY
             reply:(void (^)(NSData *, NSArray *, NSArray *, NSString *, NSString *))reply;
- (void)clickDocument:(uint64_t)documentID node:(uint64_t)node trusted:(BOOL)trusted
                 reply:(void (^)(BOOL))reply;
- (void)probePath:(NSString *)path reply:(void (^)(int, int, int))reply;
- (void)exitAfterProbe;
- (void)warmUpWithReply:(void (^)(void))reply;
@end

static uint64_t nowNS(void) {
    return clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
}

static NSString *stringFromBytes(const uint8_t *bytes, size_t len) {
    return [[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
}

@interface GustPage : NSObject
@property(copy) NSString *url;
@property(copy) NSString *contentType;
@property(strong) NSData *body;
@property(copy) NSString *error;
@property uint16_t status;
@property BOOL restrictsScripts;
@property uint64_t headersNS;
@property uint64_t fetchNS;
@property uint64_t scriptFetchNS;
@property(copy) NSArray<NSArray *> *externalScripts;
@end
@implementation GustPage
@end

@interface GustPixels : NSObject
@property(strong) NSData *bytes;
@property(strong) NSMutableArray<NSArray *> *links;
@property(copy) NSArray<NSNumber *> *timings;
@property(copy) NSString *title;
@property(copy) NSString *error;
@property(strong) NSMutableArray<NSArray *> *requestedScripts;
@end
@implementation GustPixels
@end

// The first page request starts before AppKit finishes launching, so the network round
// trips overlap process and window setup. navigate: adopts the result only for the same URL.
@interface GustEarlyLoad : NSObject
@property(copy) NSString *url;
@property(strong) GustPage *page;
@property(strong) dispatch_semaphore_t done;
@end
@implementation GustEarlyLoad
+ (instancetype)startWithURL:(NSString *)url {
    GustEarlyLoad *load = [[GustEarlyLoad alloc] init];
    load.url = url;
    load.page = [[GustPage alloc] init];
    load.done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        gust_rust_load(url.UTF8String, (__bridge void *)load.page);
        dispatch_semaphore_signal(load.done);
    });
    return load;
}
- (GustPage *)wait {
    dispatch_semaphore_wait(self.done, DISPATCH_TIME_FOREVER);
    return self.page;
}
@end

@interface GustScriptResponse : NSObject
@property(copy) NSString *source;
@property(copy) NSString *error;
@end
@implementation GustScriptResponse
@end

void gust_set_page(void *context, const uint8_t *url, size_t urlLen,
                   const uint8_t *contentType, size_t typeLen, const uint8_t *body,
                   size_t bodyLen, uint16_t status, bool restrictsScripts,
                   uint64_t headersNS, uint64_t fetchNS) {
    GustPage *page = (__bridge GustPage *)context;
    page.url = stringFromBytes(url, urlLen);
    page.contentType = stringFromBytes(contentType, typeLen);
    page.body = [NSData dataWithBytes:body length:bodyLen];
    page.status = status;
    page.restrictsScripts = restrictsScripts;
    page.headersNS = headersNS;
    page.fetchNS = fetchNS;
}

void gust_set_pixels(void *context, uint8_t *bytes, size_t len,
                     const uint8_t *title, size_t titleLen, double scrollY, double contentHeight,
                     uint64_t parse, uint64_t script,
                     uint64_t style, uint64_t layout, uint64_t raster, uint64_t render, int64_t timerDelayMS) {
    GustPixels *frame = (__bridge GustPixels *)context;
    frame.bytes = [[NSData alloc] initWithBytesNoCopy:bytes length:len
        deallocator:^(void *buffer, NSUInteger length) {
            gust_drop_pixels(buffer, length);
        }];
    frame.title = stringFromBytes(title, titleLen);
    frame.timings = @[@(parse), @(script), @(style), @(layout), @(raster), @(render), @(scrollY), @(contentHeight), @(timerDelayMS)];
}

void gust_add_link(void *context, double x, double y, double width, double height,
                   const uint8_t *href, size_t hrefLen) {
    GustPixels *frame = (__bridge GustPixels *)context;
    if (frame.links.count >= 4096 || hrefLen > 8192) {
        return;
    }
    NSString *url = stringFromBytes(href, hrefLen);
    if (url) {
        [frame.links addObject:@[@(x), @(y), @(width), @(height), url]];
    }
}

void gust_add_hit(void *context, double x, double y, double width, double height, size_t element) {
    GustPixels *frame = (__bridge GustPixels *)context;
    if (frame.links.count < 8192) {
        [frame.links addObject:@[@(x), @(y), @(width), @(height), @(element)]];
    }
}

void gust_set_error(void *context, const uint8_t *bytes, size_t len) {
    id receiver = (__bridge id)context;
    [receiver setError:stringFromBytes(bytes, len) ?: @"Operation failed"];
}

void gust_add_external_script(void *context, size_t slot, const uint8_t *src, size_t len) {
    GustPixels *result = (__bridge GustPixels *)context;
    NSString *url = stringFromBytes(src, len);
    if (url) {
        [result.requestedScripts addObject:@[@(slot), url]];
    }
}

void gust_set_script_source(void *context, const uint8_t *source, size_t len) {
    GustScriptResponse *result = (__bridge GustScriptResponse *)context;
    result.source = stringFromBytes(source, len);
}

static NSXPCInterface *makeRendererInterface(void) {
    NSXPCInterface *interface = [NSXPCInterface interfaceWithProtocol:@protocol(GustRenderer)];
    NSSet *classes = [NSSet setWithArray:@[NSArray.class, NSNumber.class, NSString.class]];
    SEL prepareSelector = @selector(prepareHTML:documentID:reply:);
    [interface setClasses:classes forSelector:prepareSelector argumentIndex:0 ofReply:YES];
    SEL renderSelector = @selector(renderHTML:documentID:scriptsAllowed:resourceScripts:width:height:scale:scrollY:reply:);
    [interface setClasses:classes forSelector:renderSelector argumentIndex:3 ofReply:NO];
    [interface setClasses:classes forSelector:renderSelector argumentIndex:1 ofReply:YES];
    [interface setClasses:classes forSelector:renderSelector argumentIndex:2 ofReply:YES];
    return interface;
}

@interface GustRendererService : NSObject <GustRenderer>
@end
@implementation GustRendererService {
    uint64_t _documentID;
    void *_document;
    BOOL _paintedDocument;
}

- (void)dealloc {
    gust_rust_close_document(_document);
}

// Called while holding the service lock, so a resize cannot replace an open document.
- (BOOL)openHTML:(NSData *)body documentID:(uint64_t)documentID
   scriptsAllowed:(BOOL)scriptsAllowed result:(GustPixels *)result {
    if (_document && _documentID == documentID) {
        return YES;
    }
    if (_documentID > documentID || !body || body.length > maxHTMLBytes) {
        result.error = @"Stale or oversized document";
        return NO;
    }
    gust_rust_close_document(_document);
    _document = gust_rust_open_document(body.bytes, body.length, scriptsAllowed,
                                       (__bridge void *)result);
    _documentID = documentID;
    _paintedDocument = NO;
    return _document != NULL;
}

- (void)prepareHTML:(NSData *)body documentID:(uint64_t)documentID
              reply:(void (^)(NSArray *, NSString *))reply {
    GustPixels *result = [[GustPixels alloc] init];
    result.requestedScripts = [NSMutableArray array];
    @synchronized (self) {
        if ([self openHTML:body documentID:documentID scriptsAllowed:YES result:result]) {
            gust_rust_collect_scripts(_document, (__bridge void *)result);
        }
    }
    reply(result.requestedScripts, result.error);
}

- (void)renderHTML:(NSData *)body documentID:(uint64_t)documentID
    scriptsAllowed:(BOOL)scriptsAllowed resourceScripts:(NSArray *)resourceScripts
             width:(uint32_t)width height:(uint32_t)height scale:(double)scale
           scrollY:(double)scrollY
             reply:(void (^)(NSData *, NSArray *, NSArray *, NSString *, NSString *))reply {
    if (!body || body.length > maxHTMLBytes || width == 0 || height == 0 ||
        (uint64_t)width * height > maxPixelCount || !isfinite(scale) ||
        scale < 0.5 || scale > 4.0) {
        reply(nil, nil, nil, nil, @"Document or viewport exceeds the renderer limits");
        return;
    }
    GustPixels *frame = [[GustPixels alloc] init];
    frame.links = [NSMutableArray array];
    @synchronized (self) {
        if ([self openHTML:body documentID:documentID scriptsAllowed:scriptsAllowed result:frame]) {
            if (!_paintedDocument) {
                for (NSArray *entry in resourceScripts) {
                    if (![entry isKindOfClass:NSArray.class] || entry.count != 2 ||
                        ![entry[0] isKindOfClass:NSNumber.class] || ![entry[1] isKindOfClass:NSString.class]) {
                        continue;
                    }
                    NSData *source = [entry[1] dataUsingEncoding:NSUTF8StringEncoding];
                    gust_rust_provide_script(_document, [entry[0] unsignedIntegerValue],
                                             source.bytes, source.length);
                }
            }
            gust_rust_paint_document(_document, width, height, scale, scrollY, !_paintedDocument,
                                     (__bridge void *)frame);
            _paintedDocument = YES;
        }
    }
    reply(frame.bytes, frame.links, frame.timings, frame.title, frame.error);
}

- (void)clickDocument:(uint64_t)documentID node:(uint64_t)node trusted:(BOOL)trusted
                 reply:(void (^)(BOOL))reply {
    BOOL cancelled = NO;
    @synchronized (self) {
        if (_document && _paintedDocument && _documentID == documentID) {
            cancelled = gust_rust_click_document(_document, (size_t)node, trusted);
        }
    }
    reply(cancelled);
}

// Starts the service process and loads fonts and text shaping state before the first page
// needs them. It touches no document and no network.
- (void)warmUpWithReply:(void (^)(void))reply {
    gust_rust_warm_up();
    reply();
}

- (void)probePath:(NSString *)path reply:(void (^)(int, int, int))reply {
    int file = open(path.fileSystemRepresentation, O_RDONLY | O_CLOEXEC);
    int fileError = file < 0 ? errno : 0;
    if (file >= 0) {
        close(file);
    }

    struct sockaddr_in destination = {
        .sin_len = sizeof(struct sockaddr_in),
        .sin_family = AF_INET,
        .sin_port = htons(9),
        .sin_addr = { .s_addr = htonl(INADDR_LOOPBACK) },
    };
    int descriptor = socket(AF_INET, SOCK_STREAM, 0);
    int networkError = descriptor < 0 ? errno : 0;
    if (descriptor >= 0) {
        if (connect(descriptor, (struct sockaddr *)&destination, sizeof(destination)) < 0) {
            networkError = errno;
        }
        close(descriptor);
    }
    reply((int)getpid(), fileError, networkError);
}

- (void)exitAfterProbe {
    _exit(0);
}

@end

@interface GustRendererDelegate : NSObject <NSXPCListenerDelegate>
@end
@implementation GustRendererDelegate
- (BOOL)listener:(NSXPCListener *)listener shouldAcceptNewConnection:(NSXPCConnection *)connection {
    (void)listener;
    connection.exportedInterface = makeRendererInterface();
    connection.exportedObject = [[GustRendererService alloc] init];
    [connection resume];
    return YES;
}
@end

void gust_run_renderer(void) {
    @autoreleasepool {
        NSXPCListener *listener = NSXPCListener.serviceListener;
        GustRendererDelegate *delegate = [[GustRendererDelegate alloc] init];
        listener.delegate = delegate;
        [listener resume];
        [NSRunLoop.currentRunLoop run];
        (void)delegate;
    }
}

static NSXPCConnection *rendererConnection(void) {
    NSXPCConnection *connection = [[NSXPCConnection alloc] initWithServiceName:rendererService];
    connection.remoteObjectInterface = makeRendererInterface();
    return connection;
}

typedef void (^GustRenderReply)(NSData *, NSArray *, NSArray *, NSString *, NSString *);

@interface GustCanvas : NSView
@property(strong) NSImage *image;
@property(copy) NSArray<NSArray *> *links;
@property(copy) void (^onLink)(NSString *);
@property(copy) void (^onTarget)(NSNumber *, NSString *);
@property(copy) void (^onResize)(void);
@property(copy) void (^onScroll)(CGFloat);
@property(copy) void (^onDraw)(void);
@end

@implementation GustCanvas

- (BOOL)isFlipped {
    return YES;
}

- (BOOL)isOpaque {
    return YES;
}

- (BOOL)acceptsFirstResponder {
    return YES;
}

- (void)setFrameSize:(NSSize)size {
    NSSize oldSize = self.frame.size;
    [super setFrameSize:size];
    if (!NSEqualSizes(oldSize, size) && self.onResize) {
        self.onResize();
    }
}

- (void)drawRect:(NSRect)dirtyRect {
    [NSColor.whiteColor setFill];
    NSRectFill(dirtyRect);
    if (self.image) {
        NSRect frame = NSMakeRect(0, 0, self.image.size.width, self.image.size.height);
        [self.image drawInRect:frame fromRect:NSZeroRect operation:NSCompositingOperationSourceOver
                    fraction:1.0 respectFlipped:YES hints:nil];
        if (self.onDraw) {
            self.onDraw();
        }
    }
}

- (void)scrollWheel:(NSEvent *)event {
    if (self.onScroll) {
        CGFloat delta = event.scrollingDeltaY;
        self.onScroll(event.hasPreciseScrollingDeltas ? -delta : -delta * 16);
    } else {
        [super scrollWheel:event];
    }
}

- (void)keyDown:(NSEvent *)event {
    if (self.onScroll && event.charactersIgnoringModifiers.length == 1) {
        switch ([event.charactersIgnoringModifiers characterAtIndex:0]) {
            case NSUpArrowFunctionKey: self.onScroll(-40); return;
            case NSDownArrowFunctionKey: self.onScroll(40); return;
            case NSPageUpFunctionKey: self.onScroll(-self.bounds.size.height * 0.9); return;
            case NSPageDownFunctionKey: self.onScroll(self.bounds.size.height * 0.9); return;
            default: break;
        }
    }
    [super keyDown:event];
}

- (void)mouseDown:(NSEvent *)event {
    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    NSString *href = nil;
    NSNumber *element = nil;
    for (NSArray *entry in self.links) {
        if (![entry isKindOfClass:NSArray.class] || entry.count != 5) {
            continue;
        }
        NSRect rect = NSMakeRect([entry[0] doubleValue], [entry[1] doubleValue],
                                 [entry[2] doubleValue], [entry[3] doubleValue]);
        if (NSMouseInRect(point, rect, YES)) {
            if ([entry[4] isKindOfClass:NSString.class]) {
                href = entry[4];
            } else if ([entry[4] isKindOfClass:NSNumber.class]) {
                element = entry[4];
            }
        }
    }
    if (element && self.onTarget) {
        self.onTarget(element, href);
    } else if (href && self.onLink) {
        self.onLink(href);
    } else {
        [super mouseDown:event];
    }
}

@end

static NSImage *imageFromPixels(NSData *data, size_t width, size_t height, double scale) {
    if (data.length != width * height * 4) {
        return nil;
    }
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)data);
    if (!space || !provider) {
        if (space) CGColorSpaceRelease(space);
        if (provider) CGDataProviderRelease(provider);
        return nil;
    }
    CGBitmapInfo format = kCGBitmapByteOrder32Little | (CGBitmapInfo)kCGImageAlphaPremultipliedFirst;
    CGImageRef image = CGImageCreate(width, height, 8, 32, width * 4, space, format,
                                    provider, NULL, false, kCGRenderingIntentDefault);
    CGDataProviderRelease(provider);
    CGColorSpaceRelease(space);
    if (!image) {
        return nil;
    }
    NSImage *result = [[NSImage alloc] initWithCGImage:image
                                                 size:NSMakeSize(width / scale, height / scale)];
    CGImageRelease(image);
    return result;
}

@interface GustBrowser : NSObject <NSApplicationDelegate, NSWindowDelegate>
@property(copy) NSString *initialURL;
@property(strong) NSWindow *window;
@property(strong) NSTextField *address;
@property(strong) NSTextField *status;
@property(strong) GustCanvas *canvas;
@property(strong) GustPage *page;
@property(strong) NSXPCConnection *renderer;
@property(strong) GustMetalPresenter *metal;
@property BOOL prefersMetal;
@property uint64_t launchStart;
@property uint64_t navigationStart;
@property uint64_t navigation;
@property uint64_t renderTicket;
@property CGFloat scrollY;
@property CGFloat contentHeight;
@property uint64_t drawnNavigation;
@property uint64_t pendingClickStart;
@property uint64_t paintedClickStart;
@property BOOL timing;
@property(copy) NSString *snapshotPath;
@property(strong) GustEarlyLoad *earlyLoad;
@end

@implementation GustBrowser

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    NSRect bounds = NSMakeRect(0, 0, 920, 640);
    self.window = [[NSWindow alloc] initWithContentRect:bounds
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                  NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable
        backing:NSBackingStoreBuffered defer:NO];
    self.window.title = @"Gust";
    self.window.minSize = NSMakeSize(360, 260);
    self.window.delegate = self;

    NSView *root = self.window.contentView;
    self.address = [NSTextField textFieldWithString:@""];
    self.address.frame = NSMakeRect(12, 606, 896, 26);
    self.address.bezeled = YES;
    self.address.bezelStyle = NSTextFieldRoundedBezel;
    self.address.drawsBackground = YES;
    self.address.placeholderString = @"Enter an HTTPS address";
    self.address.toolTip = @"Page address";
    self.address.target = self;
    self.address.action = @selector(openAddress:);
    self.address.autoresizingMask = NSViewWidthSizable | NSViewMinYMargin;
    [root addSubview:self.address];

    self.canvas = [[GustCanvas alloc] initWithFrame:NSMakeRect(0, 25, 920, 574)];
    self.canvas.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [root addSubview:self.canvas];

    self.status = [NSTextField labelWithString:@""];
    self.status.frame = NSMakeRect(12, 4, 896, 17);
    self.status.autoresizingMask = NSViewWidthSizable;
    self.status.maximumNumberOfLines = 1;
    self.status.lineBreakMode = NSLineBreakByTruncatingTail;
    self.status.textColor = NSColor.secondaryLabelColor;
    self.status.font = [NSFont systemFontOfSize:11];
    [root addSubview:self.status];

    __weak GustBrowser *weakSelf = self;
    self.canvas.onResize = ^{
        GustBrowser *browser = weakSelf;
        if (browser.metal) {
            [CATransaction begin];
            [CATransaction setDisableActions:YES];
            browser.metal.layer.frame = browser.canvas.bounds;
            [CATransaction commit];
        }
        [browser scheduleRender];
    };
    self.canvas.onScroll = ^(CGFloat delta) {
        [weakSelf scrollBy:delta];
    };
    self.canvas.onLink = ^(NSString *link) {
        [weakSelf openLink:link];
    };
    self.canvas.onTarget = ^(NSNumber *element, NSString *href) {
        [weakSelf clickElement:element defaultLink:href];
    };
    self.canvas.onDraw = ^{
        [weakSelf didDrawPage];
    };

    self.window.initialFirstResponder = self.canvas;
    [self.window center];
    [self.window makeKeyAndOrderFront:nil];
    [NSApp activate];
    [self navigate:self.initialURL];
    // Launch the sandboxed renderer while the first request is on the network.
    [self connectRenderer];
    [[self.renderer remoteObjectProxyWithErrorHandler:^(NSError *error) { (void)error; }]
        warmUpWithReply:^{}];
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)application {
    (void)application;
    return YES;
}

- (void)windowDidChangeBackingProperties:(NSNotification *)notification {
    (void)notification;
    [self scheduleRender];
}

- (void)openAddress:(NSTextField *)sender {
    NSString *entered = [sender.stringValue stringByTrimmingCharactersInSet:
        NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (entered.length > 0) {
        [self navigate:[entered containsString:@"://"] ? entered :
            [@"https://" stringByAppendingString:entered]];
    }
}

- (void)openLink:(NSString *)link {
    NSURL *absolute = [[NSURL URLWithString:link
        relativeToURL:[NSURL URLWithString:self.page.url]] absoluteURL];
    if (absolute.absoluteString) {
        [self navigate:absolute.absoluteString];
    }
}

- (void)clickElement:(NSNumber *)element defaultLink:(NSString *)href {
    uint64_t clickStart = nowNS();
    uint64_t navigation = self.navigation;
    void (^complete)(BOOL) = ^(BOOL prevented) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (navigation != self.navigation) {
                return;
            }
            if (!prevented && href.length) {
                [self openLink:href];
            } else {
                self.pendingClickStart = clickStart;
                [self render:++self.renderTicket];
            }
        });
    };
    id<GustRenderer> remote = [self.renderer remoteObjectProxyWithErrorHandler:^(NSError *error) {
        (void)error;
        complete(NO);
    }];
    [remote clickDocument:navigation node:element.unsignedLongLongValue trusted:YES reply:complete];
}

- (void)navigate:(NSString *)url {
    if (![[[NSURL URLWithString:url] scheme].lowercaseString isEqualToString:@"https"]) {
        self.status.stringValue = @"Gust currently opens HTTPS pages.";
        return;
    }
    uint64_t navigation = ++self.navigation;
    ++self.renderTicket;
    self.navigationStart = nowNS();
    self.scrollY = 0;
    self.contentHeight = 0;
    self.pendingClickStart = 0;
    self.paintedClickStart = 0;
    self.page = nil;
    self.canvas.image = nil;
    self.metal.layer.hidden = YES;
    self.canvas.links = nil;
    [self.canvas setNeedsDisplay:YES];
    self.address.stringValue = url;
    self.window.title = @"Gust";
    self.status.stringValue = @"Loading…";

    GustEarlyLoad *early = self.earlyLoad;
    self.earlyLoad = nil;
    if (![early.url isEqualToString:url]) {
        early = nil;
    }
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        GustPage *page;
        if (early) {
            page = [early wait];
        } else {
            page = [[GustPage alloc] init];
            gust_rust_load(url.UTF8String, (__bridge void *)page);
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            if (navigation != self.navigation) {
                return;
            }
            if (page.error || !page.body) {
                self.status.stringValue = page.error ?: @"The request returned no page.";
                return;
            }
            if (page.contentType.length &&
                ![page.contentType.lowercaseString hasPrefix:@"text/html"] &&
                ![page.contentType.lowercaseString hasPrefix:@"application/xhtml+xml"]) {
                self.status.stringValue = @"This response is not an HTML document.";
                return;
            }
            self.address.stringValue = page.url ?: url;
            [self preparePage:page navigation:navigation];
        });
    });
}

- (void)scrollBy:(CGFloat)delta {
    CGFloat maximum = fmax(0, self.contentHeight - self.canvas.bounds.size.height);
    CGFloat next = fmin(maximum, fmax(0, self.scrollY + delta));
    if (next != self.scrollY) {
        self.scrollY = next;
        [self scheduleRenderAfter:8];
    }
}

- (void)scheduleRender {
    [self scheduleRenderAfter:35];
}

- (void)scheduleRenderAfter:(uint64_t)milliseconds {
    if (!self.page) {
        return;
    }
    uint64_t ticket = ++self.renderTicket;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(milliseconds * NSEC_PER_MSEC)),
                   dispatch_get_main_queue(), ^{
        if (ticket == self.renderTicket) {
            [self render:ticket];
        }
    });
}

- (void)connectRenderer {
    if (!self.renderer) {
        NSXPCConnection *connection = rendererConnection();
        __weak GustBrowser *weakSelf = self;
        __weak NSXPCConnection *weakConnection = connection;
        connection.invalidationHandler = ^{
            dispatch_async(dispatch_get_main_queue(), ^{
                GustBrowser *browser = weakSelf;
                if (browser.renderer == weakConnection) {
                    browser.renderer = nil;
                }
            });
        };
        self.renderer = connection;
        [connection resume];
    }
}

- (void)showPage:(GustPage *)page navigation:(uint64_t)navigation {
    if (navigation == self.navigation) {
        self.page = page;
        [self render:self.renderTicket];
    }
}

- (void)preparePage:(GustPage *)page navigation:(uint64_t)navigation {
    if (page.restrictsScripts || !gust_rust_might_request_scripts(page.body.bytes, page.body.length)) {
        [self showPage:page navigation:navigation];
        return;
    }

    [self connectRenderer];
    id<GustRenderer> remote = [self.renderer remoteObjectProxyWithErrorHandler:^(NSError *error) {
        (void)error;
        dispatch_async(dispatch_get_main_queue(), ^{ [self showPage:page navigation:navigation]; });
    }];
    [remote prepareHTML:page.body documentID:navigation reply:^(NSArray *requests, NSString *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (navigation != self.navigation) {
                return;
            }
            if (error || requests.count == 0 || requests.count > 8) {
                [self showPage:page navigation:navigation];
                return;
            }
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                uint64_t started = nowNS();
                // Fetch every script at once. They share one HTTP/2 connection, and the
                // results are collected in document order.
                NSUInteger count = requests.count;
                NSMutableArray *results = [NSMutableArray arrayWithCapacity:count];
                for (NSUInteger index = 0; index < count; index++) {
                    [results addObject:NSNull.null];
                }
                dispatch_group_t group = dispatch_group_create();
                dispatch_queue_t queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
                NSString *documentURL = page.url;
                for (NSUInteger index = 0; index < count; index++) {
                    NSArray *entry = requests[index];
                    if (![entry isKindOfClass:NSArray.class] || entry.count != 2 ||
                        ![entry[0] isKindOfClass:NSNumber.class] || ![entry[1] isKindOfClass:NSString.class]) {
                        continue;
                    }
                    NSData *src = [entry[1] dataUsingEncoding:NSUTF8StringEncoding];
                    if (src.length == 0 || src.length > 8192) {
                        continue;
                    }
                    dispatch_group_async(group, queue, ^{
                        GustScriptResponse *response = [[GustScriptResponse alloc] init];
                        gust_rust_fetch_script(documentURL.UTF8String, src.bytes, src.length,
                                               (__bridge void *)response);
                        if (response.source) {
                            @synchronized (results) {
                                results[index] = @[entry[0], response.source];
                            }
                        }
                    });
                }
                dispatch_group_wait(group, DISPATCH_TIME_FOREVER);
                NSMutableArray<NSArray *> *scripts = [NSMutableArray array];
                for (id result in results) {
                    if (result != NSNull.null) {
                        [scripts addObject:result];
                    }
                }
                page.externalScripts = scripts;
                page.scriptFetchNS = nowNS() - started;
                dispatch_async(dispatch_get_main_queue(), ^{ [self showPage:page navigation:navigation]; });
            });
        });
    }];
}

- (void)render:(uint64_t)ticket {
    double scale = self.window.backingScaleFactor;
    uint32_t width = (uint32_t)ceil(self.canvas.bounds.size.width * scale);
    uint32_t height = (uint32_t)ceil(self.canvas.bounds.size.height * scale);
    if (!self.page || width == 0 || height == 0) {
        return;
    }
    if ((uint64_t)width * height > maxPixelCount) {
        self.status.stringValue = @"The window is too large to render.";
        return;
    }

    [self connectRenderer];

    uint64_t renderStart = nowNS();
    GustRenderReply reply = ^(NSData *data, NSArray *links, NSArray *times, NSString *title, NSString *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.renderTicket != ticket) {
                return;
            }
            if (data.length != (size_t)width * height * 4) {
                self.status.stringValue = error ?: @"The renderer returned an invalid frame.";
                return;
            }
            if (times.count >= 8) {
                self.scrollY = [times[6] doubleValue];
                self.contentHeight = [times[7] doubleValue];
            }
            self.canvas.links = links;
            self.window.title = title.length ? [title stringByAppendingString:@" — Gust"] : @"Gust";
            NSString *url = self.page.url ?: self.address.stringValue;
            self.status.stringValue = [NSString stringWithFormat:@"HTTP %u  ·  %@",
                                       self.page.status, url];
            if (self.timing && times.count >= 8) {
                fprintf(stderr, "GUST_TIMING {\"headers_ns\":%llu,\"fetch_ns\":%llu,"
                        "\"script_fetch_ns\":%llu,\"parse_ns\":%llu,\"script_ns\":%llu,"
                        "\"style_ns\":%llu,\"layout_ns\":%llu,"
                        "\"raster_ns\":%llu,\"render_ns\":%llu,\"renderer_roundtrip_ns\":%llu}\n",
                        self.page.headersNS, self.page.fetchNS, self.page.scriptFetchNS,
                        [times[0] unsignedLongLongValue],
                        [times[1] unsignedLongLongValue], [times[2] unsignedLongLongValue],
                        [times[3] unsignedLongLongValue], [times[4] unsignedLongLongValue],
                        [times[5] unsignedLongLongValue], nowNS() - renderStart);
            }
            self.paintedClickStart = self.pendingClickStart;
            self.pendingClickStart = 0;
            [self presentFrame:data width:width height:height scale:scale ticket:ticket];
            if (times.count >= 9 && [times[8] longLongValue] >= 0) {
                int64_t delay = [times[8] longLongValue];
                uint64_t navigation = self.navigation;
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, delay * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                    if (self.navigation == navigation && self.renderTicket == ticket) {
                        [self render:++self.renderTicket];
                    }
                });
            }
        });
    };
    id<GustRenderer> remote = [self.renderer remoteObjectProxyWithErrorHandler:^(NSError *error) {
        reply(nil, nil, nil, nil, error.localizedDescription);
    }];
    [remote renderHTML:self.page.body documentID:self.navigation scriptsAllowed:!self.page.restrictsScripts
        resourceScripts:self.page.externalScripts ?: @[] width:width height:height scale:scale
                 scrollY:self.scrollY reply:reply];
}

- (void)presentFrame:(NSData *)data width:(uint32_t)width height:(uint32_t)height
                scale:(double)scale ticket:(uint64_t)ticket {
    if (self.prefersMetal && !self.metal) {
        self.metal = [[GustMetalPresenter alloc] init];
        if (self.metal) {
            self.canvas.wantsLayer = YES;
            self.metal.layer.frame = self.canvas.bounds;
            [self.canvas.layer addSublayer:self.metal.layer];
        } else {
            self.prefersMetal = NO;
        }
    }
    if (self.metal) {
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        self.metal.layer.hidden = NO;
        [CATransaction commit];
        uint64_t queued = nowNS();
        __weak GustBrowser *weakSelf = self;
        BOOL accepted = [self.metal presentBGRA:data width:width height:height scale:scale
            completion:^(BOOL presented, CFTimeInterval displayTime) {
                GustBrowser *browser = weakSelf;
                if (!browser || ticket != browser.renderTicket) {
                    return;
                }
                if (presented) {
                    [browser didPresentOnMetal:displayTime queued:queued];
                } else {
                    [browser presentOnCPU:data width:width height:height scale:scale];
                }
            }];
        if (accepted) {
            return;
        }
    }
    [self presentOnCPU:data width:width height:height scale:scale];
}

- (void)presentOnCPU:(NSData *)data width:(uint32_t)width height:(uint32_t)height scale:(double)scale {
    self.metal.layer.hidden = YES;
    self.canvas.image = imageFromPixels(data, width, height, scale);
    if (!self.canvas.image) {
        self.status.stringValue = @"The renderer returned an invalid frame.";
        return;
    }
    [self.canvas setNeedsDisplay:YES];
}

- (void)didPresentOnMetal:(CFTimeInterval)displayTime queued:(uint64_t)queued {
    uint64_t observed = nowNS();
    double sinceDisplay = fmax(0.0, CACurrentMediaTime() - displayTime);
    double displayDelay = sinceDisplay * 1e9;
    uint64_t presented = displayDelay < observed ? observed - (uint64_t)displayDelay : observed;
    presented = MAX(presented, queued);
    if (self.paintedClickStart) {
        if (self.timing) {
            fprintf(stderr, "GUST_TIMING {\"click_to_present_ns\":%llu}\n",
                    presented - self.paintedClickStart);
        }
        self.paintedClickStart = 0;
    }
    if (self.drawnNavigation != self.navigation) {
        self.drawnNavigation = self.navigation;
        if (self.timing) {
            fprintf(stderr, "GUST_TIMING {\"navigation_to_present_ns\":%llu,\"launch_to_present_ns\":%llu,"
                    "\"metal_queue_to_present_ns\":%llu}\n",
                    presented - self.navigationStart, presented - self.launchStart, presented - queued);
        }
    }
}

- (void)didDrawPage {
    uint64_t drawn = nowNS();
    if (self.paintedClickStart) {
        if (self.timing) {
            fprintf(stderr, "GUST_TIMING {\"click_to_draw_ns\":%llu}\n", drawn - self.paintedClickStart);
        }
        self.paintedClickStart = 0;
    }
    if (self.drawnNavigation == self.navigation) {
        return;
    }
    self.drawnNavigation = self.navigation;
    if (self.timing) {
        fprintf(stderr, "GUST_TIMING {\"navigation_to_draw_ns\":%llu,\"launch_to_draw_ns\":%llu}\n",
                drawn - self.navigationStart, drawn - self.launchStart);
    }
    if (self.snapshotPath.length) {
        NSString *path = self.snapshotPath;
        self.snapshotPath = nil;
        dispatch_async(dispatch_get_main_queue(), ^{
            NSView *view = self.window.contentView;
            NSBitmapImageRep *bitmap = [view bitmapImageRepForCachingDisplayInRect:view.bounds];
            if (bitmap) {
                [view cacheDisplayInRect:view.bounds toBitmapImageRep:bitmap];
            }
            NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
            if (![png writeToFile:path atomically:YES]) {
                fprintf(stderr, "Could not save the Gust window snapshot.\n");
            }
        });
    }
}

@end

void gust_run_browser(const char *url, uint64_t setupNS) {
    uint64_t launchStart = nowNS() - setupNS;
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        GustBrowser *browser = [[GustBrowser alloc] init];
        browser.initialURL = [NSString stringWithUTF8String:url];
        browser.launchStart = launchStart;
        if ([browser.initialURL.lowercaseString hasPrefix:@"https://"]) {
            browser.earlyLoad = [GustEarlyLoad startWithURL:browser.initialURL];
        }
        NSDictionary<NSString *, NSString *> *environment = NSProcessInfo.processInfo.environment;
        browser.timing = [environment[@"GUST_TIMING"] isEqualToString:@"1"];
        browser.snapshotPath = environment[@"GUST_SNAPSHOT_PATH"];
        browser.prefersMetal = !browser.snapshotPath.length &&
            ![environment[@"GUST_RENDERER"] isEqualToString:@"cpu"];
        NSApp.delegate = browser;
        [NSApp run];
        (void)browser;
    }
}

static BOOL awaitSignal(dispatch_semaphore_t completion, int seconds) {
    return dispatch_semaphore_wait(completion,
        dispatch_time(DISPATCH_TIME_NOW, (int64_t)seconds * NSEC_PER_SEC)) == 0;
}

static BOOL permissionDenied(int code) {
    return code == EACCES || code == EPERM;
}

int gust_verify_renderer(const char *probePath) {
    @autoreleasepool {
        NSString *path = [NSString stringWithUTF8String:probePath];
        if (!path.isAbsolutePath || access(probePath, R_OK) != 0) {
            fprintf(stderr, "Provide an absolute path to an existing file readable by the browser.\n");
            return 1;
        }

        NSXPCConnection *connection = rendererConnection();
        dispatch_semaphore_t interrupted = dispatch_semaphore_create(0);
        connection.interruptionHandler = ^{ dispatch_semaphore_signal(interrupted); };
        connection.invalidationHandler = ^{ dispatch_semaphore_signal(interrupted); };
        [connection resume];

        dispatch_semaphore_t probed = dispatch_semaphore_create(0);
        __block BOOL restricted = NO;
        id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
            fprintf(stderr, "Renderer connection: %s\n", error.localizedDescription.UTF8String);
            dispatch_semaphore_signal(probed);
        }];
        [remote probePath:path reply:^(int rendererPID, int fileError, int networkError) {
            restricted = rendererPID != getpid() && permissionDenied(fileError) &&
                permissionDenied(networkError);
            fprintf(stderr, "Renderer pid=%d, file=%s, network=%s\n", rendererPID,
                    strerror(fileError), strerror(networkError));
            dispatch_semaphore_signal(probed);
        }];
        if (!awaitSignal(probed, 10) || !restricted) {
            [connection invalidate];
            return 1;
        }

        [remote exitAfterProbe];
        if (!awaitSignal(interrupted, 10)) {
            [connection invalidate];
            return 1;
        }

        dispatch_semaphore_t rendered = dispatch_semaphore_create(0);
        __block BOOL producedFrame = NO;
        id<GustRenderer> next = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
            fprintf(stderr, "Renderer recovery: %s\n", error.localizedDescription.UTF8String);
            dispatch_semaphore_signal(rendered);
        }];
        NSData *body = [@"<!doctype html><title>Before script</title><body><h1>Renderer recovery</h1>"
                         "<script>document.querySelector('title').textContent = 'Scripted recovery';</script>"
                       dataUsingEncoding:NSUTF8StringEncoding];
        [next renderHTML:body documentID:1 scriptsAllowed:YES resourceScripts:@[] width:200 height:100 scale:1 scrollY:0
            reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
                (void)links;
                (void)timing;
                producedFrame = !error && data.length == 200 * 100 * 4
                    && [title isEqualToString:@"Scripted recovery"];
                dispatch_semaphore_signal(rendered);
            }];
        // launchd may throttle a helper that exits soon after startup.
        BOOL recovered = awaitSignal(rendered, 20) && producedFrame;
        dispatch_semaphore_t timerDone = dispatch_semaphore_create(0);
        __block BOOL timerPassed = NO;
        NSData *timerBody = [@"<!doctype html><title>Before timer</title><body>"
                              "<div id='box' style='width:100px;height:80px;background:red'></div>"
                              "<script>setTimeout(() => { document.querySelector('title').textContent = 'After timer'; "
                              "document.getElementById('box').style.background = 'blue'; }, 100);</script>"
                            dataUsingEncoding:NSUTF8StringEncoding];
        uint64_t timerStart = nowNS();
        if (recovered) {
            [next renderHTML:timerBody documentID:2 scriptsAllowed:YES resourceScripts:@[] width:200 height:100 scale:1 scrollY:0
                reply:^(NSData *initial, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
                    (void)links;
                    if (error || initial.length != 200 * 100 * 4 || timing.count < 9 ||
                        ![title isEqualToString:@"Before timer"] || [timing[8] longLongValue] < 0) {
                        dispatch_semaphore_signal(timerDone);
                        return;
                    }
                    int64_t delay = [timing[8] longLongValue];
                    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, delay * NSEC_PER_MSEC), dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
                        [next renderHTML:timerBody documentID:2 scriptsAllowed:YES resourceScripts:@[] width:200 height:100 scale:1 scrollY:0
                            reply:^(NSData *updated, NSArray *updatedLinks, NSArray *updatedTiming, NSString *updatedTitle, NSString *updatedError) {
                                (void)updatedLinks;
                                (void)updatedTiming;
                                timerPassed = !updatedError && updated.length == initial.length &&
                                    ![updated isEqualToData:initial] && [updatedTitle isEqualToString:@"After timer"] &&
                                    nowNS() - timerStart >= 100 * NSEC_PER_MSEC;
                                dispatch_semaphore_signal(timerDone);
                            }];
                    });
                }];
        }
        BOOL timerVerified = recovered && awaitSignal(timerDone, 10) && timerPassed;
        [connection invalidate];
        fprintf(stderr, "Browser survived renderer exit; replacement frame %s.\n",
                recovered ? "received" : "missing");
        fprintf(stderr, "Renderer delayed timer frame %s.\n", timerVerified ? "verified" : "failed");
        return recovered && timerVerified ? 0 : 1;
    }
}
