#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <QuartzCore/CATransaction.h>
#import "graphics/metal.h"
#import "window/chrome.h"
#import "net/downloads.h"
#import "media/media.h"
#import "net/modules.h"
#import "net/page-socket.h"

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <stdint.h>
#include <stdbool.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#import "test-hooks.h"

#if GUST_TEST_HOOKS
// net.m: TEST ONLY loopback trust anchor for scripted runs (see GUST_TEST_FIXTURE_ROOT below).
extern void gust_set_test_fixture_root(const uint8_t *der, size_t length);
#endif

static NSString *const rendererService = @"dev.gust.browser.renderer";
static const NSUInteger maxCSPBytes = 64u * 1024u;
// What document.cookie shows when a document opens, and how many assignments one reply may carry.
static const NSUInteger maxCookieBytes = 64u * 1024u;
static const NSUInteger maxCookieWritesPerReply = 64;
static const NSUInteger maxHTMLBytes = 8u * 1024u * 1024u;
static const NSUInteger maxPixelCount = 16u * 1024u * 1024u;
// External scripts (64), stylesheets and modules a document may request.
static const NSUInteger maxExternalResources = 96;
// Bytes of external scripts and stylesheets one document may pull in, so 64 large scripts cannot
// exhaust the browser or renderer process.
static const NSUInteger maxResourceBytesPerPage = 48u * 1024u * 1024u;
static const NSUInteger maxModuleImportBatch = 256;
static const NSUInteger maxDocumentModuleImports = 64;
// Scripts a page may insert at run time: per reply, and fetched per document.
static const NSUInteger maxScriptFetchBatch = 64;
static const NSUInteger maxScriptErrorsPerReply = 16;
static const NSUInteger maxScriptErrorBytes = 1024;
static const NSUInteger maxDocumentInsertedScripts = 256;

static NSOperationQueue *ResourceQueue(void) {
    static NSOperationQueue *queue;
    static dispatch_once_t initialize;
    dispatch_once(&initialize, ^{
        queue = [[NSOperationQueue alloc] init];
        queue.maxConcurrentOperationCount = 8;
        queue.qualityOfService = NSQualityOfServiceUserInitiated;
    });
    return queue;
}

extern void gust_rust_load(const char *url, void *context);
// A navigation another page started (a link, a GET form): the initiator decides which SameSite
// cookies the request carries. Address bar, bookmark, reload and history loads use gust_rust_load.
extern void gust_rust_load_from(const char *url, const char *initiator, void *context);
extern void gust_rust_warm_up(void);
extern void gust_rust_post_form(const char *url, const char *documentURL, const char *body,
                               void *context);
extern size_t gust_rust_document_cookies(const char *url, uint8_t *buffer, size_t capacity);
extern bool gust_rust_set_document_cookie(const char *url, const char *value);
extern void gust_rust_drain_cookie_writes(void *document, void *context);
extern void *gust_rust_open_document(const uint8_t *body, size_t len, bool scriptsAllowed,
                                    const uint8_t *url, size_t urlLen, const uint8_t *csp, size_t cspLen,
                                    const uint8_t *cookies, size_t cookiesLen, void *context);
extern void gust_rust_close_document(void *document);
extern bool gust_rust_click_document(void *document, size_t node, bool trusted);
extern bool gust_rust_form_input(const void *document, size_t node, void *result);
extern bool gust_rust_form_set_input(void *document, size_t node, const uint8_t *value, size_t len);
extern bool gust_rust_form_submission(const void *document, size_t node, bool implicit, void *result);
extern bool gust_rust_might_request_resources(const uint8_t *body, size_t len);
extern void gust_rust_collect_resources(const void *document, bool stylesAllowed, void *context);
// cors: 0 for a plain load, 1 for crossorigin="anonymous", 2 for "use-credentials". A CORS load
// is refused unless the server's Access-Control-Allow-Origin names the document's origin.
extern void gust_rust_fetch_resource(const char *documentURL, const uint8_t *src, size_t len,
                                     bool stylesheet, uint8_t cors, void *context);
extern void gust_rust_provide_resource(void *document, size_t slot, const uint8_t *source, size_t len,
                                        bool stylesheet);
extern void gust_rust_provide_script_url(void *document, size_t slot, const char *url);
extern void gust_rust_provide_module(void *document, size_t slot, const char *key);
extern void gust_rust_provide_module_source(void *document, const char *key, const uint8_t *source, size_t len);
extern void gust_rust_provide_module_edge(void *document, const char *importer, const char *specifier, const char *resolved);
extern void gust_rust_drain_module_imports(void *document, void *context);
// Scripts inserted at run time that the browser must fetch, and the answer for one of them.
extern void gust_rust_drain_script_fetches(void *document, void *context);
extern void gust_rust_drain_script_errors(void *document, void *context);
extern bool gust_rust_complete_inserted_script(void *document, uint32_t token, const uint8_t *source,
                                               size_t len, const char *url, const char *error);
extern bool gust_rust_complete_module_import(void *document, uint32_t request, const char *key, const char *error);
extern void gust_rust_drain_sockets(void *document, void *context);
extern void gust_rust_socket_event(void *document, uint32_t socket, uint8_t kind, const uint8_t *text,
                                   size_t len, uint16_t code, bool clean);
extern bool gust_rust_video_event(void *document, size_t node, const char *source, uint8_t kind, double currentTime,
                                  double duration, bool paused, bool ended, uint8_t ready, uint8_t network);
extern void gust_rust_buffered_video(const void *document, size_t node, const char *key, void *context);
extern void gust_rust_paint_document(void *document, uint32_t width, uint32_t height,
                                    double scale, double scrollY, bool reportInitial, void *context);
extern void gust_drop_pixels(uint8_t *pixels, size_t len);

@protocol GustRenderer
// documentURL and csp describe the document's origin and its enforced Content-Security-Policy
// header. The renderer applies the policy script by script; it never sees the network. cookies
// is what document.cookie shows when the document opens (no HttpOnly cookies); the page's writes
// come back as a trailing @[@"cookie", @[assignments]] row and are applied to the browser's jar.
- (void)prepareHTML:(NSData *)body documentID:(uint64_t)documentID
        documentURL:(NSString *)documentURL csp:(NSString *)csp cookies:(NSString *)cookies
    scriptsAllowed:(BOOL)scriptsAllowed stylesAllowed:(BOOL)stylesAllowed
              reply:(void (^)(NSArray *, NSString *))reply;
- (void)renderHTML:(NSData *)body
        documentID:(uint64_t)documentID
       documentURL:(NSString *)documentURL
               csp:(NSString *)csp
           cookies:(NSString *)cookies
    scriptsAllowed:(BOOL)scriptsAllowed
     stylesAllowed:(BOOL)stylesAllowed
    resources:(NSArray *)resources
             width:(uint32_t)width
            height:(uint32_t)height
             scale:(double)scale
           scrollY:(double)scrollY
             reply:(void (^)(NSData *, NSArray *, NSArray *, NSString *, NSString *))reply;
- (void)clickDocument:(uint64_t)documentID node:(uint64_t)node trusted:(BOOL)trusted
                 reply:(void (^)(BOOL, NSString *, BOOL, NSArray *))reply;
- (void)endFormInput:(uint64_t)documentID node:(uint64_t)node value:(NSString *)value
             submit:(BOOL)submit reply:(void (^)(NSArray *))reply;
- (void)socketEvent:(uint64_t)documentID socket:(uint32_t)socket kind:(uint8_t)kind text:(NSString *)text
               code:(uint16_t)code clean:(BOOL)clean reply:(void (^)(NSArray *))reply;
- (void)completeModuleImport:(uint64_t)documentID request:(uint32_t)request graph:(NSArray *)graph
                       error:(NSString *)error reply:(void (^)(BOOL, NSArray *))reply;
// Answers one script the page inserted at run time (a trailing @[@"script", @[@[token, url, cors]]]
// row asked for it): its source and final URL, or an error message.
- (void)completeInsertedScript:(uint64_t)documentID token:(uint32_t)token source:(NSString *)source
                           url:(NSString *)url error:(NSString *)error
                         reply:(void (^)(BOOL, NSArray *))reply;
- (void)videoEvent:(uint64_t)documentID node:(uint64_t)node source:(NSString *)source
              kind:(uint8_t)kind time:(double)time
          duration:(double)duration paused:(BOOL)paused ended:(BOOL)ended ready:(uint8_t)ready
           network:(uint8_t)network reply:(void (^)(BOOL))reply;
- (void)bufferedVideo:(uint64_t)documentID node:(uint64_t)node key:(NSString *)key
                reply:(void (^)(NSData *))reply;
- (void)probePath:(NSString *)path reply:(void (^)(int, int, int))reply;
- (void)exitAfterProbe;
- (void)warmUpWithReply:(void (^)(void))reply;
@end

static uint64_t nowNS(void) {
    return clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
}

// The cookies a script at `url` may read, taken from the browsing session's jar.
static NSString *GustDocumentCookies(NSString *url) {
    if (url.length == 0) return @"";
    uint8_t stack[4096];
    size_t needed = gust_rust_document_cookies(url.UTF8String, stack, sizeof stack);
    if (needed == 0 || needed > maxCookieBytes) return @"";
    if (needed <= sizeof stack) {
        return [[NSString alloc] initWithBytes:stack length:needed encoding:NSUTF8StringEncoding] ?: @"";
    }
    NSMutableData *large = [NSMutableData dataWithLength:needed];
    if (gust_rust_document_cookies(url.UTF8String, large.mutableBytes, large.length) != needed) return @"";
    return [[NSString alloc] initWithBytes:large.bytes length:needed encoding:NSUTF8StringEncoding] ?: @"";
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
@property(copy) NSString *csp;
@property BOOL restrictsScripts;
@property BOOL restrictsStyles;
@property BOOL restrictsForms;
@property BOOL restrictsSockets;
@property BOOL restrictsMedia;
@property uint64_t headersNS;
@property uint64_t fetchNS;
@property uint64_t resourceFetchNS;
@property(copy) NSArray<NSArray *> *externalResources;
@end
@implementation GustPage
@end

// The first page request starts before AppKit finishes launching, so its network round trips
// overlap process and window setup. navigate: adopts the result once, and only for the same URL
// in the first tab; any other navigation loads normally. Download claims behave as in a normal
// load because gust_run_browser enables them before this starts.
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

@interface GustFormResult : NSObject
@property(copy) NSString *value;
@property BOOL password;
@property(strong) NSMutableArray *submission;
@end
@implementation GustFormResult
@end

void gust_set_form_input(void *context, const uint8_t *value, size_t len, bool password) {
    GustFormResult *result = (__bridge GustFormResult *)context;
    result.value = stringFromBytes(value, len);
    result.password = password;
}

void gust_set_form_action(void *context, const uint8_t *action, size_t len, bool post) {
    GustFormResult *result = (__bridge GustFormResult *)context;
    NSString *url = stringFromBytes(action, len);
    if (url) result.submission = [NSMutableArray arrayWithArray:@[url, @(post)]];
}

void gust_add_form_field(void *context, const uint8_t *name, size_t nameLen,
                         const uint8_t *value, size_t valueLen) {
    GustFormResult *result = (__bridge GustFormResult *)context;
    NSString *field = stringFromBytes(name, nameLen);
    NSString *content = stringFromBytes(value, valueLen);
    if (field && content) [result.submission addObject:@[field, content]];
}

@interface GustPixels : NSObject
@property(strong) NSData *bytes;
@property(strong) NSMutableArray<NSArray *> *links;
@property(copy) NSArray<NSNumber *> *timings;
@property(copy) NSString *title;
@property(copy) NSString *error;
@property(strong) NSMutableArray<NSArray *> *requestedResources;
@end
@implementation GustPixels
@end

@interface GustResourceResponse : NSObject
@property(copy) NSString *source;
@property(copy) NSString *url;
@property(copy) NSString *error;
@end
@implementation GustResourceResponse
@end

void gust_set_page(void *context, const uint8_t *url, size_t urlLen,
                   const uint8_t *contentType, size_t typeLen, const uint8_t *body,
                   size_t bodyLen, uint16_t status, const uint8_t *csp, size_t cspLen,
                   bool restrictsScripts, bool restrictsStyles,
                   bool restrictsForms, bool restrictsSockets, bool restrictsMedia,
                   uint64_t headersNS, uint64_t fetchNS) {
    GustPage *page = (__bridge GustPage *)context;
    page.url = stringFromBytes(url, urlLen);
    page.contentType = stringFromBytes(contentType, typeLen);
    page.body = [NSData dataWithBytes:body length:bodyLen];
    page.status = status;
    page.csp = stringFromBytes(csp, cspLen) ?: @"";
    // A policy the renderer cannot take whole is not enforced halfway: scripts stay off.
    page.restrictsScripts = restrictsScripts || cspLen > maxCSPBytes;
    page.restrictsStyles = restrictsStyles;
    page.restrictsForms = restrictsForms;
    page.restrictsSockets = restrictsSockets;
    page.restrictsMedia = restrictsMedia;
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

void gust_add_video(void *context, double x, double y, double width, double height, size_t element,
                    const uint8_t *source, size_t len, bool muted, bool controls) {
    GustPixels *frame = (__bridge GustPixels *)context;
    NSString *url = len <= 8192 ? stringFromBytes(source, len) : nil;
    if (url.length) {
        [frame.links addObject:@[@(x), @(y), @(width), @(height), @[@(element), url, @(muted), @(controls)]]];
    }
}

void gust_set_buffered_video(void *context, const uint8_t *bytes, size_t len) {
    GustPixels *result = (__bridge GustPixels *)context;
    if (len <= 32 * 1024 * 1024) {
        result.bytes = [NSData dataWithBytes:bytes length:len];
    }
}

void gust_add_socket_command(void *context, uint8_t kind, uint32_t socket, const uint8_t *bytes,
                             size_t len, uint16_t code) {
    NSMutableArray *commands = (__bridge NSMutableArray *)context;
    NSString *text = len > 0 ? stringFromBytes(bytes, len) : @"";
    if (text) [commands addObject:@[@(kind), @(socket), text, @(code)]];
}

void gust_add_cookie_write(void *context, const uint8_t *bytes, size_t len) {
    NSMutableArray *writes = (__bridge NSMutableArray *)context;
    NSString *assignment = len > 0 && len <= 8192 ? stringFromBytes(bytes, len) : nil;
    if (assignment && writes.count < maxCookieWritesPerReply) [writes addObject:assignment];
}

void gust_add_module_import(void *context, uint32_t request, const uint8_t *referrer,
                            size_t referrerLen, const uint8_t *specifier, size_t specifierLen) {
    NSMutableArray *commands = (__bridge NSMutableArray *)context;
    NSString *base = referrerLen == 0 ? @"" : referrerLen <= 8192
        ? stringFromBytes(referrer, referrerLen) : nil;
    NSString *input = specifierLen > 0 && specifierLen <= 8192
        ? stringFromBytes(specifier, specifierLen) : nil;
    [commands addObject:@[@(request), base ?: @"", base && input ? input : @""]];
}

// Appends the page's document.cookie assignments as a trailing @[@"cookie", @[...]] row.
static void AppendCookieWrites(void *document, NSMutableArray *output) {
    NSMutableArray *writes = [NSMutableArray array];
    gust_rust_drain_cookie_writes(document, (__bridge void *)writes);
    if (writes.count) [output addObject:@[@"cookie", writes]];
}

void gust_add_script_error(void *context, const uint8_t *message, size_t len) {
    NSMutableArray *errors = (__bridge NSMutableArray *)context;
    NSString *text = len > 0 ? stringFromBytes(message, MIN(len, maxScriptErrorBytes)) : nil;
    if (text && errors.count < maxScriptErrorsPerReply) [errors addObject:text];
}

// Appends the errors scripts and the script policy produced since the last reply as a trailing
// @[@"errors", @[...]] row. The browser prints them when GUST_TIMING is set.
static void AppendScriptErrors(void *document, NSMutableArray *output) {
    NSMutableArray *errors = [NSMutableArray array];
    gust_rust_drain_script_errors(document, (__bridge void *)errors);
    if (errors.count) [output addObject:@[@"errors", errors]];
}

void gust_add_script_fetch(void *context, uint32_t token, const uint8_t *url, size_t urlLen, uint8_t cors) {
    NSMutableArray *fetches = (__bridge NSMutableArray *)context;
    NSString *address = urlLen > 0 && urlLen <= 8192 ? stringFromBytes(url, urlLen) : nil;
    if (address && fetches.count < maxScriptFetchBatch) [fetches addObject:@[@(token), address, @(cors)]];
}

// Appends the scripts the page inserted at run time as a trailing @[@"script", @[...]] row and
// remembers which tokens may be answered.
static void AppendScriptFetches(void *document, NSMutableArray *output, NSMutableSet<NSNumber *> *pending) {
    NSMutableArray *fetches = [NSMutableArray array];
    gust_rust_drain_script_fetches(document, (__bridge void *)fetches);
    if (fetches.count) {
        for (NSArray *fetch in fetches) [pending addObject:fetch[0]];
        [output addObject:@[@"script", fetches]];
    }
}

static void AppendModuleImports(void *document, NSMutableArray *output, NSMutableSet<NSNumber *> *pending) {
    NSMutableArray *imports = [NSMutableArray array];
    gust_rust_drain_module_imports(document, (__bridge void *)imports);
    if (imports.count) {
        for (NSArray *command in imports) [pending addObject:command[0]];
        [output addObject:@[@"module", imports]];
    }
}

void gust_set_error(void *context, const uint8_t *bytes, size_t len) {
    id receiver = (__bridge id)context;
    [receiver setError:stringFromBytes(bytes, len) ?: @"Operation failed"];
}

void gust_add_external_resource(void *context, size_t slot, uint8_t kind, const uint8_t *src, size_t len) {
    GustPixels *result = (__bridge GustPixels *)context;
    NSString *url = stringFromBytes(src, len);
    if (url) {
        [result.requestedResources addObject:@[@(slot), @(kind), url]];
    }
}

static BOOL IsResourceEntry(NSArray *entry) {
    return [entry isKindOfClass:NSArray.class] && entry.count == 3 &&
        [entry[0] isKindOfClass:NSNumber.class] && [entry[1] isKindOfClass:NSNumber.class] &&
        [entry[2] isKindOfClass:NSString.class];
}

static BOOL IsModuleGraph(NSArray *payload) {
    if (![payload isKindOfClass:NSArray.class] || payload.count != 2 ||
        ![payload[0] isKindOfClass:NSString.class] || ![payload[1] isKindOfClass:NSArray.class] ||
        [payload[1] count] > 32) return NO;
    NSUInteger sourceBytes = 0;
    BOOL hasEntry = NO;
    for (NSArray *record in payload[1]) {
        if (![record isKindOfClass:NSArray.class] || record.count != 3 ||
            ![record[0] isKindOfClass:NSString.class] || ![record[1] isKindOfClass:NSString.class] ||
            ![record[2] isKindOfClass:NSArray.class] || [record[2] count] > 32) return NO;
        if ([record[0] isEqual:payload[0]]) hasEntry = YES;
        NSUInteger length = [record[1] lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
        if (length > 256 * 1024 || length > 1024 * 1024 - sourceBytes) return NO;
        sourceBytes += length;
        for (NSArray *edge in record[2]) {
            if (![edge isKindOfClass:NSArray.class] || edge.count != 2 ||
                ![edge[0] isKindOfClass:NSString.class] || ![edge[1] isKindOfClass:NSString.class]) return NO;
        }
    }
    return hasEntry;
}

static void InstallModuleSources(void *document, NSArray *payload) {
    for (NSArray *record in payload[1]) {
        const char *key = [record[0] UTF8String];
        NSData *source = [record[1] dataUsingEncoding:NSUTF8StringEncoding];
        gust_rust_provide_module_source(document, key, source.bytes, source.length);
        for (NSArray *edge in record[2]) {
            gust_rust_provide_module_edge(document, key, [edge[0] UTF8String], [edge[1] UTF8String]);
        }
    }
}

static void InstallModuleGraph(void *document, NSUInteger slot, NSArray *payload) {
    if (IsModuleGraph(payload)) {
        gust_rust_provide_module(document, slot, [payload[0] UTF8String]);
        InstallModuleSources(document, payload);
    }
}

void gust_set_resource_source(void *context, const uint8_t *source, size_t len) {
    GustResourceResponse *result = (__bridge GustResourceResponse *)context;
    result.source = stringFromBytes(source, len);
}

void gust_set_resource_url(void *context, const uint8_t *url, size_t len) {
    GustResourceResponse *result = (__bridge GustResourceResponse *)context;
    if (len > 0 && len <= 8192) result.url = stringFromBytes(url, len);
}

static NSXPCInterface *makeRendererInterface(void) {
    NSXPCInterface *interface = [NSXPCInterface interfaceWithProtocol:@protocol(GustRenderer)];
    NSSet *classes = [NSSet setWithArray:@[NSArray.class, NSNumber.class, NSString.class]];
    SEL prepareSelector = @selector(prepareHTML:documentID:documentURL:csp:cookies:scriptsAllowed:stylesAllowed:reply:);
    [interface setClasses:classes forSelector:prepareSelector argumentIndex:0 ofReply:YES];
    SEL renderSelector = @selector(renderHTML:documentID:documentURL:csp:cookies:scriptsAllowed:stylesAllowed:resources:width:height:scale:scrollY:reply:);
    [interface setClasses:classes forSelector:renderSelector argumentIndex:7 ofReply:NO];
    [interface setClasses:classes forSelector:renderSelector argumentIndex:1 ofReply:YES];
    [interface setClasses:classes forSelector:renderSelector argumentIndex:2 ofReply:YES];
    [interface setClasses:classes forSelector:@selector(clickDocument:node:trusted:reply:)
           argumentIndex:3 ofReply:YES];
    [interface setClasses:classes forSelector:@selector(endFormInput:node:value:submit:reply:)
           argumentIndex:0 ofReply:YES];
    [interface setClasses:classes forSelector:@selector(socketEvent:socket:kind:text:code:clean:reply:)
             argumentIndex:0 ofReply:YES];
    SEL insertedSelector = @selector(completeInsertedScript:token:source:url:error:reply:);
    [interface setClasses:classes forSelector:insertedSelector argumentIndex:1 ofReply:YES];
    SEL moduleSelector = @selector(completeModuleImport:request:graph:error:reply:);
    [interface setClasses:classes forSelector:moduleSelector argumentIndex:2 ofReply:NO];
    [interface setClasses:classes forSelector:moduleSelector argumentIndex:1 ofReply:YES];
    return interface;
}

@interface GustRendererService : NSObject <GustRenderer>
@end
@implementation GustRendererService {
    uint64_t _documentID;
    void *_document;
    BOOL _paintedDocument;
    BOOL _scriptsAllowed;
    NSMutableSet<NSNumber *> *_pendingModuleImports;
    NSMutableSet<NSNumber *> *_pendingInsertedScripts;
}

- (void)dealloc {
    gust_rust_close_document(_document);
}

// Called while holding the service lock, so a resize cannot replace an open document.
- (BOOL)openHTML:(NSData *)body documentID:(uint64_t)documentID
     documentURL:(NSString *)documentURL csp:(NSString *)csp cookies:(NSString *)cookies
   scriptsAllowed:(BOOL)scriptsAllowed result:(GustPixels *)result {
    if (_document && _documentID == documentID) {
        return YES;
    }
    if (_documentID > documentID || !body || body.length > maxHTMLBytes) {
        result.error = @"Stale or oversized document";
        return NO;
    }
    NSData *urlBytes = [documentURL ?: @"" dataUsingEncoding:NSUTF8StringEncoding];
    NSData *cspBytes = [csp ?: @"" dataUsingEncoding:NSUTF8StringEncoding];
    NSData *cookieBytes = [cookies ?: @"" dataUsingEncoding:NSUTF8StringEncoding];
    if (!cookieBytes || cookieBytes.length > maxCookieBytes) cookieBytes = [NSData data];
    if (!urlBytes || !cspBytes || urlBytes.length > 8192 || cspBytes.length > maxCSPBytes) {
        // Never run a document under a policy that was cut short.
        scriptsAllowed = NO;
        cspBytes = [NSData data];
    }
    gust_rust_close_document(_document);
    _document = gust_rust_open_document(body.bytes, body.length, scriptsAllowed,
                                       urlBytes.bytes, urlBytes.length, cspBytes.bytes, cspBytes.length,
                                       cookieBytes.bytes, cookieBytes.length, (__bridge void *)result);
    _documentID = documentID;
    _paintedDocument = NO;
    _scriptsAllowed = scriptsAllowed;
    _pendingModuleImports = [NSMutableSet set];
    _pendingInsertedScripts = [NSMutableSet set];
    return _document != NULL;
}

- (void)prepareHTML:(NSData *)body documentID:(uint64_t)documentID
        documentURL:(NSString *)documentURL csp:(NSString *)csp cookies:(NSString *)cookies
    scriptsAllowed:(BOOL)scriptsAllowed stylesAllowed:(BOOL)stylesAllowed
              reply:(void (^)(NSArray *, NSString *))reply {
    GustPixels *result = [[GustPixels alloc] init];
    result.requestedResources = [NSMutableArray array];
    @synchronized (self) {
        if ([self openHTML:body documentID:documentID documentURL:documentURL csp:csp cookies:cookies
            scriptsAllowed:scriptsAllowed result:result]) {
            gust_rust_collect_resources(_document, stylesAllowed, (__bridge void *)result);
        }
    }
    reply(result.requestedResources, result.error);
}

- (void)renderHTML:(NSData *)body documentID:(uint64_t)documentID
       documentURL:(NSString *)documentURL csp:(NSString *)csp cookies:(NSString *)cookies
    scriptsAllowed:(BOOL)scriptsAllowed stylesAllowed:(BOOL)stylesAllowed resources:(NSArray *)resources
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
        if ([self openHTML:body documentID:documentID documentURL:documentURL csp:csp cookies:cookies
            scriptsAllowed:scriptsAllowed result:frame]) {
            if (!_paintedDocument && resources.count <= maxExternalResources) {
                for (NSArray *entry in resources) {
                    if ([entry isKindOfClass:NSArray.class] && entry.count == 3 &&
                        [entry[0] isKindOfClass:NSNumber.class] && [entry[1] isEqual:@2]) {
                        if (scriptsAllowed) InstallModuleGraph(_document, [entry[0] unsignedIntegerValue], entry[2]);
                        continue;
                    }
                    BOOL hasScriptURL = [entry isKindOfClass:NSArray.class] && entry.count == 4 &&
                        [entry[0] isKindOfClass:NSNumber.class] && [entry[1] isEqual:@0] &&
                        [entry[2] isKindOfClass:NSString.class] && [entry[3] isKindOfClass:NSString.class];
                    if (!hasScriptURL && !IsResourceEntry(entry)) continue;
                    BOOL stylesheet = [entry[1] boolValue];
                    if (stylesheet ? !stylesAllowed : !scriptsAllowed) continue;
                    NSData *source = [entry[2] dataUsingEncoding:NSUTF8StringEncoding];
                    gust_rust_provide_resource(_document, [entry[0] unsignedIntegerValue],
                                                source.bytes, source.length, stylesheet);
                    if (hasScriptURL) {
                        gust_rust_provide_script_url(_document, [entry[0] unsignedIntegerValue],
                                                     [entry[3] UTF8String]);
                    }
                }
            }
            gust_rust_paint_document(_document, width, height, scale, scrollY, !_paintedDocument,
                                     (__bridge void *)frame);
            NSMutableArray *commands = [NSMutableArray array];
            gust_rust_drain_sockets(_document, (__bridge void *)commands);
            if (commands.count) [frame.links addObject:@[@"socket", commands]];
            AppendModuleImports(_document, frame.links, _pendingModuleImports);
            AppendScriptFetches(_document, frame.links, _pendingInsertedScripts);
            AppendScriptErrors(_document, frame.links);
            AppendCookieWrites(_document, frame.links);
            _paintedDocument = YES;
        }
    }
    reply(frame.bytes, frame.links, frame.timings, frame.title, frame.error);
}

- (void)socketEvent:(uint64_t)documentID socket:(uint32_t)socket kind:(uint8_t)kind text:(NSString *)text
               code:(uint16_t)code clean:(BOOL)clean reply:(void (^)(NSArray *))reply {
    NSMutableArray *commands = [NSMutableArray array];
    @synchronized (self) {
        if (_document && _paintedDocument && _documentID == documentID && text.length <= 64 * 1024) {
            NSData *bytes = [text dataUsingEncoding:NSUTF8StringEncoding];
            gust_rust_socket_event(_document, socket, kind, bytes.bytes, bytes.length, code, clean);
            gust_rust_drain_sockets(_document, (__bridge void *)commands);
            AppendModuleImports(_document, commands, _pendingModuleImports);
            AppendScriptFetches(_document, commands, _pendingInsertedScripts);
            AppendScriptErrors(_document, commands);
                AppendCookieWrites(_document, commands);
        }
    }
    reply(commands);
}

- (void)completeModuleImport:(uint64_t)documentID request:(uint32_t)request graph:(NSArray *)graph
                       error:(NSString *)error reply:(void (^)(BOOL, NSArray *))reply {
    BOOL accepted = NO;
    NSMutableArray *commands = [NSMutableArray array];
    @synchronized (self) {
        if (_document && _paintedDocument && _scriptsAllowed && _documentID == documentID &&
            [_pendingModuleImports containsObject:@(request)]) {
            [_pendingModuleImports removeObject:@(request)];
            const char *key = NULL;
            if (IsModuleGraph(graph)) {
                InstallModuleSources(_document, graph);
                key = [graph[0] UTF8String];
            }
            const char *message = key ? NULL : [(error.length <= 256 && error.length
                ? error : @"Dynamic module import failed") UTF8String];
            accepted = gust_rust_complete_module_import(_document, request, key, message);
            if (accepted) {
                NSMutableArray *sockets = [NSMutableArray array];
                gust_rust_drain_sockets(_document, (__bridge void *)sockets);
                if (sockets.count) [commands addObject:@[@"socket", sockets]];
                AppendModuleImports(_document, commands, _pendingModuleImports);
                AppendScriptFetches(_document, commands, _pendingInsertedScripts);
                AppendScriptErrors(_document, commands);
                AppendCookieWrites(_document, commands);
            }
        }
    }
    reply(accepted, commands);
}

- (void)completeInsertedScript:(uint64_t)documentID token:(uint32_t)token source:(NSString *)source
                           url:(NSString *)url error:(NSString *)error
                         reply:(void (^)(BOOL, NSArray *))reply {
    BOOL accepted = NO;
    NSMutableArray *commands = [NSMutableArray array];
    @synchronized (self) {
        if (_document && _paintedDocument && _scriptsAllowed && _documentID == documentID &&
            [_pendingInsertedScripts containsObject:@(token)]) {
            [_pendingInsertedScripts removeObject:@(token)];
            NSData *bytes = source.length ? [source dataUsingEncoding:NSUTF8StringEncoding] : [NSData data];
            BOOL usable = !error.length && url.length && url.length <= 8192 && bytes.length <= 16u * 1024u * 1024u;
            const char *message = usable ? NULL : [(error.length && error.length <= 256
                ? error : @"The script could not be loaded") UTF8String];
            accepted = gust_rust_complete_inserted_script(_document, token, bytes.bytes, bytes.length,
                                                          usable ? url.UTF8String : NULL, message);
            if (accepted) {
                NSMutableArray *sockets = [NSMutableArray array];
                gust_rust_drain_sockets(_document, (__bridge void *)sockets);
                if (sockets.count) [commands addObject:@[@"socket", sockets]];
                AppendModuleImports(_document, commands, _pendingModuleImports);
                AppendScriptFetches(_document, commands, _pendingInsertedScripts);
                AppendScriptErrors(_document, commands);
                AppendCookieWrites(_document, commands);
            }
        }
    }
    reply(accepted, commands);
}

- (void)videoEvent:(uint64_t)documentID node:(uint64_t)node source:(NSString *)source
              kind:(uint8_t)kind time:(double)time
          duration:(double)duration paused:(BOOL)paused ended:(BOOL)ended ready:(uint8_t)ready
           network:(uint8_t)network reply:(void (^)(BOOL))reply {
    BOOL changed = NO;
    @synchronized (self) {
        if (_document && _paintedDocument && _documentID == documentID && source.length > 0) {
            changed = gust_rust_video_event(_document, (size_t)node, source.UTF8String, kind, time, duration,
                                            paused, ended, ready, network);
        }
    }
    reply(changed);
}

- (void)bufferedVideo:(uint64_t)documentID node:(uint64_t)node key:(NSString *)key
                reply:(void (^)(NSData *))reply {
    GustPixels *result = [[GustPixels alloc] init];
    @synchronized (self) {
        if (_document && _paintedDocument && _documentID == documentID && key.length <= 48 &&
            [key hasPrefix:@"gust-media:"]) {
            gust_rust_buffered_video(_document, (size_t)node, key.UTF8String, (__bridge void *)result);
        }
    }
    reply(result.bytes);
}

- (void)clickDocument:(uint64_t)documentID node:(uint64_t)node trusted:(BOOL)trusted
                 reply:(void (^)(BOOL, NSString *, BOOL, NSArray *))reply {
    BOOL cancelled = NO;
    GustFormResult *result = [[GustFormResult alloc] init];
    @synchronized (self) {
        if (_document && _paintedDocument && _documentID == documentID) {
            cancelled = gust_rust_click_document(_document, (size_t)node, trusted);
            if (!cancelled && !gust_rust_form_input(_document, (size_t)node, (__bridge void *)result)) {
                if (!gust_rust_form_submission(_document, (size_t)node, false, (__bridge void *)result)) {
                    result.submission = nil;
                }
            }
        }
    }
    reply(cancelled, result.value, result.password, result.submission);
}

- (void)endFormInput:(uint64_t)documentID node:(uint64_t)node value:(NSString *)value
             submit:(BOOL)submit reply:(void (^)(NSArray *))reply {
    GustFormResult *result = [[GustFormResult alloc] init];
    NSData *bytes = [value dataUsingEncoding:NSUTF8StringEncoding];
    @synchronized (self) {
        if (_document && _paintedDocument && _documentID == documentID && bytes &&
            gust_rust_form_set_input(_document, (size_t)node, bytes.bytes, bytes.length) && submit) {
            if (!gust_rust_form_submission(_document, (size_t)node, true, (__bridge void *)result)) {
                result.submission = nil;
            }
        }
    }
    reply(result.submission);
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
// The presented frame. Assigned to the backing layer's contents so Core Animation
// uploads the bitmap once, instead of drawing a full-window NSImage through Core
// Graphics (which cost ~350 MiB of transient graphics memory per frame).
@property(nonatomic, readonly) CGImageRef frameImage;
@property double frameScale;
// Set the frame (retained), or nil to clear it.
- (void)setFrameImage:(CGImageRef)image scale:(double)scale;
@property(copy) NSArray<NSArray *> *links;
@property(copy) void (^onLink)(NSString *);
@property(copy) void (^onTarget)(NSNumber *, NSString *);
@property(copy) void (^onVideo)(NSArray *);
// Option-click on a link, and the right-click menu of a link.
@property(copy) void (^onDownloadLink)(NSString *);
@property(copy) NSMenu *(^menuForLink)(NSString *);
@property(copy) void (^onResize)(void);
@property(copy) void (^onScroll)(CGFloat);
@property(copy) void (^onDraw)(void);
@end

@implementation GustCanvas {
    CGImageRef _frameImage;
}

- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.wantsLayer = YES;
        self.layerContentsRedrawPolicy = NSViewLayerContentsRedrawOnSetNeedsDisplay;
        self.layer.backgroundColor = CGColorGetConstantColor(kCGColorWhite);
        self.layer.opaque = YES;
        self.layer.contentsGravity = kCAGravityTopLeft;
        self.frameScale = 1.0;
    }
    return self;
}

- (void)dealloc {
    if (_frameImage) CGImageRelease(_frameImage);
}

- (CGImageRef)frameImage {
    return _frameImage;
}

- (void)setFrameImage:(CGImageRef)image scale:(double)scale {
    if (image) CGImageRetain(image);
    if (_frameImage) CGImageRelease(_frameImage);
    _frameImage = image;
    self.frameScale = scale > 0 ? scale : 1.0;
    [self setNeedsDisplay:YES];
}

- (BOOL)wantsUpdateLayer {
    return YES;
}

- (void)updateLayer {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.layer.contentsScale = self.frameScale;
    self.layer.contents = _frameImage ? (__bridge id)_frameImage : nil;
    [CATransaction commit];
    if (_frameImage && self.onDraw) {
        self.onDraw();
    }
}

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

// Only reached when AppKit renders the view without its layer (view snapshots).
- (void)drawRect:(NSRect)dirtyRect {
    [NSColor.whiteColor setFill];
    NSRectFill(dirtyRect);
    if (_frameImage) {
        CGContextRef context = NSGraphicsContext.currentContext.CGContext;
        CGFloat scale = self.frameScale;
        CGRect frame = CGRectMake(0, 0, CGImageGetWidth(_frameImage) / scale,
                                  CGImageGetHeight(_frameImage) / scale);
        CGContextSaveGState(context);
        CGContextTranslateCTM(context, 0, frame.size.height);
        CGContextScaleCTM(context, 1, -1);
        CGContextDrawImage(context, frame, _frameImage);
        CGContextRestoreGState(context);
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

- (NSMenu *)menuForEvent:(NSEvent *)event {
    if (!self.menuForLink) return nil;
    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    NSString *href = nil;
    for (NSArray *entry in self.links) {
        if (![entry isKindOfClass:NSArray.class] || entry.count != 5 || ![entry[4] isKindOfClass:NSString.class]) {
            continue;
        }
        NSRect rect = NSMakeRect([entry[0] doubleValue], [entry[1] doubleValue],
                                 [entry[2] doubleValue], [entry[3] doubleValue]);
        if (NSMouseInRect(point, rect, YES)) href = entry[4];
    }
    return href ? self.menuForLink(href) : nil;
}

- (void)mouseDown:(NSEvent *)event {
    [self.window makeFirstResponder:self];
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
            } else if ([entry[4] isKindOfClass:NSArray.class] && self.onVideo) {
                self.onVideo(entry);
                return;
            }
        }
    }
    if (href && (event.modifierFlags & NSEventModifierFlagOption) && self.onDownloadLink) {
        self.onDownloadLink(href);
        return;
    }
    if (self.onTarget) {
        self.onTarget(element, href);
    } else if (href && self.onLink) {
        self.onLink(href);
    } else {
        [super mouseDown:event];
    }
}

@end

// Wraps the renderer's BGRA frame without copying it; the image keeps `data` alive.
static CGImageRef cgImageFromPixels(NSData *data, size_t width, size_t height) {
    if (data.length != width * height * 4) {
        return NULL;
    }
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)data);
    if (!space || !provider) {
        if (space) CGColorSpaceRelease(space);
        if (provider) CGDataProviderRelease(provider);
        return NULL;
    }
    CGBitmapInfo format = kCGBitmapByteOrder32Little | (CGBitmapInfo)kCGImageAlphaPremultipliedFirst;
    CGImageRef image = CGImageCreate(width, height, 8, 32, width * 4, space, format,
                                    provider, NULL, false, kCGRenderingIntentDefault);
    CGDataProviderRelease(provider);
    CGColorSpaceRelease(space);
    return image;
}

static BOOL sameHTTPSOrigin(NSURL *first, NSURL *second) {
    return [first.scheme.lowercaseString isEqualToString:@"https"] &&
        [second.scheme.lowercaseString isEqualToString:@"https"] &&
        first.host.length && [first.host.lowercaseString isEqualToString:second.host.lowercaseString] &&
        [(first.port ?: @443) isEqualToNumber:(second.port ?: @443)] &&
        !second.user && !second.password;
}

static NSString *encodeFormValue(NSString *value) {
    NSCharacterSet *allowed = [NSCharacterSet characterSetWithCharactersInString:
        @"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789*-._"];
    return [[value stringByAddingPercentEncodingWithAllowedCharacters:allowed]
        stringByReplacingOccurrencesOfString:@"%20" withString:@"+"];
}

static BOOL ReduceMotionPreferred(void) {
    return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
}

// Transient message shown as a rounded toast at the page's lower left. It is a
// label inside a visual-effect box; hiding or changing the label resizes and
// shows or hides the box, so callers just set stringValue and hidden.
@interface GustStatusLabel : NSTextField
@end
@implementation GustStatusLabel
- (void)gustRelayout {
    NSView *box = self.superview;
    NSView *host = box.superview;
    if (!box || !host) return;
    CGFloat maxWidth = MAX(120, host.bounds.size.width - 24 - 28);
    NSSize size = [self.cell cellSizeForBounds:NSMakeRect(0, 0, maxWidth, 10000)];
    size.width = MIN(maxWidth, ceil(size.width));
    size.height = ceil(size.height);
    box.frame = NSMakeRect(12, 12, size.width + 28, size.height + 18);
    self.frame = NSMakeRect(14, 9, size.width, size.height);
}
- (void)setStringValue:(NSString *)value {
    [super setStringValue:value];
    if (!self.hidden) [self gustRelayout];
}
- (void)setHidden:(BOOL)hidden {
    [super setHidden:hidden];
    NSView *box = self.superview;
    if (!hidden) [self gustRelayout];
    if (box.hidden == hidden) return;
    if (hidden || ReduceMotionPreferred()) { box.hidden = hidden; box.alphaValue = 1; return; }
    box.alphaValue = 0;
    box.hidden = NO;
    [NSAnimationContext runAnimationGroup:^(NSAnimationContext *context) {
        context.duration = 0.18;
        box.animator.alphaValue = 1;
    }];
}
@end

@interface GustTab : NSObject
@property(copy) NSString *title;
@property(copy) NSString *url;
@property(strong) GustPage *page;
@property(strong) NSXPCConnection *renderer;
@property(strong) NSMutableArray<NSString *> *history;
@property NSInteger historyIndex;
@property uint64_t navigation;
@property uint64_t navigationStart;
@property(copy) NSString *loadError;
@property BOOL secureConnection;
@property BOOL loading;
@property(strong) GustChromeTabItem *chromeItem;
@property BOOL retriedRenderer;
@property(copy) NSArray<NSOperation *> *resourceRequests;
@property(strong) NSMutableDictionary<NSNumber *, GustPageSocket *> *pageSockets;
@property(strong) NSMutableDictionary<NSNumber *, NSOperation *> *moduleImports;
@property NSUInteger moduleImportCount;
@property(strong) NSMutableDictionary<NSNumber *, NSOperation *> *scriptFetches;
@property NSUInteger scriptFetchCount;
@property CGFloat scrollY;
@property CGFloat contentHeight;
- (void)cancelResourceRequests;
- (void)cancelPageSockets;
- (void)cancelModuleImports;
- (void)cancelScriptFetches;
@end
@implementation GustTab
- (instancetype)init {
    if ((self = [super init])) {
        _title = @"New Tab"; _url = @""; _history = [NSMutableArray array]; _historyIndex = -1;
        _chromeItem = [[GustChromeTabItem alloc] init];
    }
    return self;
}
- (void)cancelResourceRequests {
    for (NSOperation *request in self.resourceRequests) [request cancel];
    self.resourceRequests = nil;
}
- (void)cancelModuleImports {
    for (NSOperation *operation in self.moduleImports.allValues) [operation cancel];
    self.moduleImports = nil;
    self.moduleImportCount = 0;
}
- (void)cancelScriptFetches {
    for (NSOperation *operation in self.scriptFetches.allValues) [operation cancel];
    self.scriptFetches = nil;
    self.scriptFetchCount = 0;
}
- (void)cancelPageSockets {
    NSArray<GustPageSocket *> *sockets = self.pageSockets.allValues;
    [self.pageSockets removeAllObjects];
    for (GustPageSocket *socket in sockets) [socket cancel];
}
@end

@interface GustBrowser : NSObject <NSApplicationDelegate, NSWindowDelegate, GustChromeViewDelegate,
                                   NSTextFieldDelegate, GustDownloadsControllerDelegate>
@property(copy) NSString *initialURL;
@property(strong) GustEarlyLoad *earlyLoad;
@property(strong) GustChromeView *chrome;
@property(strong) NSMutableArray<GustTab *> *tabs;
@property(strong) GustTab *activeTab;
@property uint64_t nextNavigation;
@property(strong) NSMutableArray<NSString *> *closedTabURLs;
@property uint64_t tabSelection;
@property BOOL navigatingHistory;
@property(strong) NSWindow *window;
@property(strong) NSTextField *address;
@property(strong) NSTextField *status;
@property(strong) GustCanvas *canvas;
@property(strong) NSView *inlineVideo;
@property(copy) NSArray *inlineVideoMetadata;
@property uint64_t inlineVideoGeneration;
@property double inlineVideoTime;
@property double inlineVideoDuration;
@property BOOL inlineVideoPaused;
@property BOOL inlineVideoEnded;
@property uint8_t inlineVideoReady;
@property uint8_t inlineVideoNetwork;
@property(strong) NSTextField *formEditor;
@property(strong) NSNumber *formNode;
@property uint64_t pageInteraction;
@property(strong) GustPage *page;
@property(strong) NSXPCConnection *renderer;
@property(strong) GustMetalPresenter *metal;
@property BOOL prefersMetal;
// A presenter whose drawables are never shown while the window is visible (no GPU presentation in this
// session) is dropped after the first failure: it keeps ~125 MiB of Metal state alive and every frame would be presented twice.
@property BOOL metalEverPresented;
@property NSUInteger metalFailures;
@property uint64_t launchStart;
@property uint64_t navigationStart;
@property uint64_t navigation;
@property uint64_t renderTicket;
@property uint64_t renderingTicket;
@property CGFloat scrollY;
@property BOOL scrollPending;
@property BOOL scrollRenderScheduled;
@property BOOL scrollFrameReady;
@property uint64_t socketPaintNavigation;
@property CGFloat scrollFrameOffset;
@property CGFloat contentHeight;
@property uint64_t drawnNavigation;
@property uint64_t pendingClickStart;
@property uint64_t paintedClickStart;
@property BOOL timing;
@property(copy) NSString *snapshotPath;
@end

@implementation GustBrowser

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    NSRect bounds = NSMakeRect(0, 0, 920, 640);
    self.window = [[NSWindow alloc] initWithContentRect:bounds
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                  NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable | NSWindowStyleMaskFullSizeContentView
        backing:NSBackingStoreBuffered defer:NO];
    self.window.title = @"Gust";
    self.window.titlebarAppearsTransparent = YES;
    self.window.titleVisibility = NSWindowTitleHidden;
    self.window.minSize = NSMakeSize(420, 260);
    self.window.delegate = self;
    self.window.collectionBehavior |= NSWindowCollectionBehaviorFullScreenPrimary;
    self.window.titlebarSeparatorStyle = NSTitlebarSeparatorStyleNone;
    self.closedTabURLs = [NSMutableArray array];

    NSView *root = self.window.contentView;
    self.chrome = [[GustChromeView alloc] initWithFrame:NSMakeRect(0, 640 - GustChromeHeight, 920, GustChromeHeight)];
    self.chrome.autoresizingMask = NSViewWidthSizable | NSViewMinYMargin;
    self.chrome.delegate = self;
    [root addSubview:self.chrome];
    self.address = self.chrome.addressField;
    self.address.target = self;
    self.address.action = @selector(openAddress:);
    self.chrome.backButton.target = self; self.chrome.backButton.action = @selector(goBack:);
    self.chrome.forwardButton.target = self; self.chrome.forwardButton.action = @selector(goForward:);
    self.chrome.reloadButton.target = self; self.chrome.reloadButton.action = @selector(reloadOrStop:);
    self.chrome.newTabButton.target = self; self.chrome.newTabButton.action = @selector(newTab:);
    self.chrome.bookmarkButton.target = self; self.chrome.bookmarkButton.action = @selector(bookmark:);
    self.chrome.menuButton.target = self; self.chrome.menuButton.action = @selector(showMenu:);

    self.canvas = [[GustCanvas alloc] initWithFrame:NSMakeRect(0, 0, 920, 640 - GustChromeHeight)];
    self.canvas.clipsToBounds = YES;
    self.canvas.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [root addSubview:self.canvas positioned:NSWindowBelow relativeTo:self.chrome];
    NSVisualEffectView *statusBox = [[NSVisualEffectView alloc] initWithFrame:NSMakeRect(12, 12, 200, 30)];
    statusBox.material = NSVisualEffectMaterialMenu;
    statusBox.blendingMode = NSVisualEffectBlendingModeWithinWindow;
    statusBox.state = NSVisualEffectStateActive;
    statusBox.wantsLayer = YES;
    statusBox.layer.cornerRadius = 10;
    statusBox.layer.cornerCurve = kCACornerCurveContinuous;
    statusBox.layer.borderWidth = 0.5;
    statusBox.layer.borderColor = [NSColor.separatorColor CGColor];
    statusBox.autoresizingMask = NSViewMaxXMargin | NSViewMaxYMargin;
    statusBox.hidden = YES;
    GustStatusLabel *statusLabel = [[GustStatusLabel alloc] initWithFrame:NSMakeRect(14, 9, 172, 16)];
    statusLabel.editable = NO;
    statusLabel.selectable = NO;
    statusLabel.bordered = NO;
    statusLabel.drawsBackground = NO;
    statusLabel.font = [NSFont systemFontOfSize:13];
    statusLabel.textColor = NSColor.labelColor;
    statusLabel.lineBreakMode = NSLineBreakByWordWrapping;
    statusLabel.maximumNumberOfLines = 0;
    statusLabel.hidden = YES;
    [statusBox addSubview:statusLabel];
    self.status = statusLabel;
    [root addSubview:statusBox positioned:NSWindowAbove relativeTo:self.canvas];
    self.tabs = [NSMutableArray array];
    GustTab *first = [[GustTab alloc] init];
    [self.tabs addObject:first];
    self.activeTab = first;
    [self updateChrome];
    [self installMenu];
    [self connectDownloads];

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
    self.canvas.onVideo = ^(NSArray *entry) { [weakSelf playInlineVideo:entry]; };
    self.canvas.onDownloadLink = ^(NSString *link) { [weakSelf downloadLink:link]; };
    self.canvas.menuForLink = ^NSMenu *(NSString *link) { return [weakSelf contextMenuForLink:link]; };
    self.canvas.onDraw = ^{
        [weakSelf didDrawPage];
    };

    self.window.initialFirstResponder = self.canvas;
    [self.window center];
    [self.window makeKeyAndOrderFront:nil];
    [NSApp activate];
    [self navigate:self.initialURL];
    [self warmRendererForTab:self.activeTab];
}

- (void)updateChrome {
    NSMutableArray<GustChromeTabItem *> *items = [NSMutableArray array];
    for (GustTab *tab in self.tabs) {
        GustChromeTabItem *item = tab.chromeItem;
        BOOL placeholder = !tab.title.length || [tab.title isEqualToString:@"New Tab"] ||
            [tab.title isEqualToString:@"Loading…"] || [tab.title isEqualToString:tab.url];
        item.title = placeholder ? @"" : tab.title;
        item.URLString = tab.url ?: @"";
        item.loading = tab.loading;
        item.failed = tab.loadError.length > 0;
        [items addObject:item];
    }
    NSUInteger activeIndex = [self.tabs indexOfObject:self.activeTab];
    [self.chrome setTabItems:items activeIndex:activeIndex == NSNotFound ? 0 : activeIndex];
    self.chrome.backButton.enabled = self.activeTab.historyIndex > 0;
    self.chrome.forwardButton.enabled = self.activeTab.historyIndex + 1 < (NSInteger)self.activeTab.history.count;
    self.chrome.addressStatus = !self.activeTab.url.length ? GustAddressStatusEmpty
        : self.activeTab.loadError.length ? GustAddressStatusFailed
        : self.activeTab.loading ? GustAddressStatusLoading
        : self.activeTab.secureConnection ? GustAddressStatusSecure : GustAddressStatusEmpty;
    self.chrome.loading = self.activeTab.loading;
    self.chrome.reloadButton.enabled = self.activeTab.url.length > 0;
    self.chrome.bookmarkButton.enabled = self.activeTab.url.length > 0;
    self.chrome.bookmarked = [[[NSUserDefaults standardUserDefaults] stringArrayForKey:@"GustBookmarks"]
        containsObject:self.activeTab.url];
}

- (void)saveActiveTab {
    self.activeTab.page = self.page;
    self.activeTab.renderer = self.renderer;
    self.activeTab.navigation = self.navigation;
    self.activeTab.scrollY = self.scrollY;
    self.activeTab.contentHeight = self.contentHeight;
}

- (void)selectTab:(GustTab *)tab {
    if (!tab || tab == self.activeTab) return;
    [self.window makeFirstResponder:self.canvas];
    [self saveActiveTab];
    [self stopInlineVideo];
    ++self.renderTicket;
    ++self.tabSelection;
    self.scrollPending = NO;
    self.scrollFrameReady = NO;
    self.activeTab = tab;
    self.status.hidden = YES;
    self.page = tab.page;
    self.renderer = tab.renderer;
    self.navigation = tab.navigation;
    self.scrollY = tab.scrollY;
    self.contentHeight = tab.contentHeight;
    self.navigationStart = tab.navigationStart;
    self.pendingClickStart = 0;
    self.paintedClickStart = 0;
    [self.canvas setFrameImage:NULL scale:1.0];
    self.canvas.links = nil;
    self.metal.layer.hidden = YES;
    [self.canvas setNeedsDisplay:YES];
    [self.window makeFirstResponder:self.canvas];
    self.address.stringValue = tab.url ?: @"";
    [self updateChrome];
    if (tab.url.length) {
        self.window.title = [tab.title stringByAppendingString:@" — Gust"];
        if (self.page) {
            tab.retriedRenderer = NO;
            [self render:self.renderTicket];
        } else if (tab.loadError) {
            self.status.stringValue = tab.loadError;
            self.status.hidden = NO;
        }
    } else {
        self.window.title = @"Gust";
        [self.window makeFirstResponder:self.address];
    }
}

- (void)chromeView:(GustChromeView *)view didSelectTabAtIndex:(NSUInteger)index {
    (void)view; if (index < self.tabs.count) [self selectTab:self.tabs[index]];
}
- (void)chromeView:(GustChromeView *)view didCloseTabAtIndex:(NSUInteger)index {
    (void)view;
    if (index >= self.tabs.count) return;
    GustTab *closing = self.tabs[index];
    if (self.tabs.count == 1) { [self.window close]; return; }
    if (closing.url.length) {
        [self.closedTabURLs addObject:closing.url];
        if (self.closedTabURLs.count > 25) [self.closedTabURLs removeObjectAtIndex:0];
    }
    BOOL active = closing == self.activeTab;
    // Like other browsers, closing the selected tab selects the one to its right.
    if (active) [self selectTab:self.tabs[index + 1 < self.tabs.count ? index + 1 : index - 1]];
    [self.tabs removeObject:closing];
    [closing cancelResourceRequests];
    [closing cancelPageSockets];
    [closing cancelModuleImports];
    [closing cancelScriptFetches];
    [closing.renderer invalidate];
    [self updateChrome];
}
- (void)chromeView:(GustChromeView *)view didMoveTabFromIndex:(NSUInteger)from toIndex:(NSUInteger)to {
    (void)view;
    if (from >= self.tabs.count || to >= self.tabs.count || from == to) return;
    GustTab *moving = self.tabs[from];
    [self.tabs removeObjectAtIndex:from];
    [self.tabs insertObject:moving atIndex:to];
    [self updateChrome];
}
- (void)chromeView:(GustChromeView *)view didRequestAction:(GustTabAction)action forTabAtIndex:(NSUInteger)index {
    (void)view;
    if (index >= self.tabs.count) return;
    GustTab *target = self.tabs[index];
    if (action == GustTabActionDuplicate) {
        NSString *url = target.url;
        GustTab *tab = [[GustTab alloc] init];
        [self.tabs insertObject:tab atIndex:index + 1];
        [self selectTab:tab];
        if (url.length) [self navigate:url];
        return;
    }
    NSMutableArray<GustTab *> *doomed = [NSMutableArray array];
    for (NSUInteger i = 0; i < self.tabs.count; i++) {
        if (action == GustTabActionCloseOthers && i != index) [doomed addObject:self.tabs[i]];
        if (action == GustTabActionCloseToRight && i > index) [doomed addObject:self.tabs[i]];
    }
    if (self.activeTab != target && [doomed containsObject:self.activeTab]) [self selectTab:target];
    for (GustTab *tab in doomed) {
        if (tab.url.length) [self.closedTabURLs addObject:tab.url];
        [self.tabs removeObject:tab];
        [tab cancelResourceRequests];
        [tab cancelPageSockets];
        [tab cancelModuleImports];
        [tab.renderer invalidate];
    }
    [self updateChrome];
}
- (void)chromeViewDidCancelAddressEditing:(GustChromeView *)view {
    (void)view;
    [self.window makeFirstResponder:self.canvas];
}
- (void)newTab:(id)sender {
    (void)sender;
    GustTab *tab = [[GustTab alloc] init];
    [self.tabs addObject:tab];
    [self selectTab:tab];
    [self warmRendererForTab:tab];
}
- (void)reopenClosedTab:(id)sender {
    (void)sender;
    NSString *url = self.closedTabURLs.lastObject;
    if (!url) return;
    [self.closedTabURLs removeLastObject];
    GustTab *tab = [[GustTab alloc] init];
    [self.tabs addObject:tab];
    [self selectTab:tab];
    [self navigate:url];
}
- (void)closeTab:(id)sender {
    (void)sender; [self chromeView:self.chrome didCloseTabAtIndex:[self.tabs indexOfObject:self.activeTab]];
}
- (void)selectPreviousTab:(id)sender {
    (void)sender;
    NSUInteger index = [self.tabs indexOfObject:self.activeTab];
    [self selectTab:self.tabs[index == 0 ? self.tabs.count - 1 : index - 1]];
}
- (void)selectNextTab:(id)sender {
    (void)sender;
    NSUInteger index = [self.tabs indexOfObject:self.activeTab];
    [self selectTab:self.tabs[(index + 1) % self.tabs.count]];
}
- (void)focusAddress:(id)sender {
    (void)sender;
    ++self.pageInteraction;
    [self.window makeFirstResponder:self.address];
    [self.address selectText:nil];
}
- (void)goBack:(id)sender {
    (void)sender; if (self.activeTab.historyIndex <= 0) return;
    self.activeTab.historyIndex--; self.navigatingHistory = YES;
    [self navigate:self.activeTab.history[self.activeTab.historyIndex]]; self.navigatingHistory = NO;
}
- (void)goForward:(id)sender {
    (void)sender; if (self.activeTab.historyIndex + 1 >= (NSInteger)self.activeTab.history.count) return;
    self.activeTab.historyIndex++; self.navigatingHistory = YES;
    [self navigate:self.activeTab.history[self.activeTab.historyIndex]]; self.navigatingHistory = NO;
}
- (void)stopLoading:(id)sender {
    (void)sender;
    GustTab *tab = self.activeTab;
    if (!tab.loading) return;
    // Bumping the navigation makes the in-flight load's completion a no-op.
    [tab cancelResourceRequests];
    [tab cancelPageSockets];
    [tab cancelModuleImports];
    tab.navigation = self.navigation = ++self.nextNavigation;
    ++self.renderTicket;
    tab.loading = NO;
    tab.title = tab.url;
    self.status.hidden = YES;
    [self updateChrome];
}
- (void)reloadOrStop:(id)sender {
    if (self.activeTab.loading) [self stopLoading:sender];
    else [self reload:sender];
}
- (void)reload:(id)sender {
    (void)sender; if (!self.activeTab.url.length) return;
    self.navigatingHistory = YES; [self navigate:self.activeTab.url]; self.navigatingHistory = NO;
}
- (void)bookmark:(id)sender {
    (void)sender; if (!self.activeTab.url.length) return;
    NSMutableArray *bookmarks = [[[NSUserDefaults standardUserDefaults] stringArrayForKey:@"GustBookmarks"] mutableCopy] ?: [NSMutableArray array];
    if ([bookmarks containsObject:self.activeTab.url]) [bookmarks removeObject:self.activeTab.url];
    else [bookmarks addObject:self.activeTab.url];
    [[NSUserDefaults standardUserDefaults] setObject:bookmarks forKey:@"GustBookmarks"];
    [self updateChrome];
}
- (void)openBookmark:(NSMenuItem *)item { [self navigate:item.representedObject]; }
- (void)showMenu:(NSButton *)sender {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"Browser"];
    NSMenuItem *newItem = [menu addItemWithTitle:@"New Tab" action:@selector(newTab:) keyEquivalent:@"t"];
    newItem.target = self;
    NSMenuItem *reopen = [menu addItemWithTitle:@"Reopen Closed Tab" action:@selector(reopenClosedTab:) keyEquivalent:@"t"];
    reopen.keyEquivalentModifierMask = NSEventModifierFlagCommand | NSEventModifierFlagShift;
    reopen.target = self;
    reopen.enabled = self.closedTabURLs.count > 0;
    [menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *header = [[NSMenuItem alloc] initWithTitle:@"Bookmarks" action:nil keyEquivalent:@""];
    header.enabled = NO;
    [menu addItem:header];
    for (NSString *url in [[NSUserDefaults standardUserDefaults] stringArrayForKey:@"GustBookmarks"]) {
        NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:url action:@selector(openBookmark:) keyEquivalent:@""];
        item.target = self; item.representedObject = url; [menu addItem:item];
    }
    if (menu.numberOfItems == 4) {
        NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:@"No bookmarks yet" action:nil keyEquivalent:@""];
        item.enabled = NO;
        [menu addItem:item];
    }
    [menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *downloads = [menu addItemWithTitle:@"Downloads" action:@selector(toggleDownloads:) keyEquivalent:@"j"];
    downloads.keyEquivalentModifierMask = NSEventModifierFlagCommand | NSEventModifierFlagShift;
    downloads.target = self;
    NSMenuItem *video = [menu addItemWithTitle:@"Open Video URL…" action:@selector(openVideoURL:) keyEquivalent:@"v"];
    video.keyEquivalentModifierMask = NSEventModifierFlagCommand | NSEventModifierFlagOption;
    video.target = self;
    [menu popUpMenuPositioningItem:nil atLocation:NSMakePoint(NSWidth(sender.bounds) - 220, NSHeight(sender.bounds) + 4)
                            inView:sender];
}
static NSMenuItem *AddItem(NSMenu *menu, NSString *title, SEL action, NSString *key,
                           NSEventModifierFlags modifiers, id target) {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:action keyEquivalent:key];
    item.keyEquivalentModifierMask = modifiers;
    item.target = target;
    [menu addItem:item];
    return item;
}
static NSMenu *AddSubmenu(NSMenu *main, NSString *title) {
    NSMenuItem *item = [[NSMenuItem alloc] init];
    NSMenu *menu = [[NSMenu alloc] initWithTitle:title];
    item.submenu = menu;
    [main addItem:item];
    return menu;
}
- (void)installMenu {
    const NSEventModifierFlags cmd = NSEventModifierFlagCommand, shift = NSEventModifierFlagShift,
        opt = NSEventModifierFlagOption, ctrl = NSEventModifierFlagControl;
    NSMenu *main = [[NSMenu alloc] initWithTitle:@"Main"];
    NSMenu *app = AddSubmenu(main, @"Gust");
    AddItem(app, @"About Gust", @selector(orderFrontStandardAboutPanel:), @"", 0, nil);
    [app addItem:NSMenuItem.separatorItem];
    AddItem(app, @"Hide Gust", @selector(hide:), @"h", cmd, nil);
    AddItem(app, @"Hide Others", @selector(hideOtherApplications:), @"h", cmd | opt, nil);
    AddItem(app, @"Show All", @selector(unhideAllApplications:), @"", 0, nil);
    [app addItem:NSMenuItem.separatorItem];
    AddItem(app, @"Quit Gust", @selector(terminate:), @"q", cmd, nil);

    NSMenu *file = AddSubmenu(main, @"File");
    AddItem(file, @"New Tab", @selector(newTab:), @"t", cmd, self);
    AddItem(file, @"Open Location", @selector(focusAddress:), @"l", cmd, self);
    [file addItem:NSMenuItem.separatorItem];
    AddItem(file, @"Close Tab", @selector(closeTab:), @"w", cmd, self);
    AddItem(file, @"Reopen Closed Tab", @selector(reopenClosedTab:), @"t", cmd | shift, self);
    AddItem(file, @"Close Window", @selector(performClose:), @"w", cmd | shift, nil);
    [file addItem:NSMenuItem.separatorItem];
    AddItem(file, @"Open Video URL…", @selector(openVideoURL:), @"v", cmd | opt, self);

    NSMenu *edit = AddSubmenu(main, @"Edit");
    AddItem(edit, @"Undo", @selector(undo:), @"z", cmd, nil);
    AddItem(edit, @"Redo", @selector(redo:), @"z", cmd | shift, nil);
    [edit addItem:NSMenuItem.separatorItem];
    AddItem(edit, @"Cut", @selector(cut:), @"x", cmd, nil);
    AddItem(edit, @"Copy", @selector(copy:), @"c", cmd, nil);
    AddItem(edit, @"Paste", @selector(paste:), @"v", cmd, nil);
    AddItem(edit, @"Select All", @selector(selectAll:), @"a", cmd, nil);

    NSMenu *view = AddSubmenu(main, @"View");
    AddItem(view, @"Reload Page", @selector(reload:), @"r", cmd, self);
    AddItem(view, @"Stop", @selector(stopLoading:), @".", cmd, self);
    [view addItem:NSMenuItem.separatorItem];
    AddItem(view, @"Enter Full Screen", @selector(toggleFullScreen:), @"f", cmd | ctrl, nil);

    NSMenu *history = AddSubmenu(main, @"History");
    AddItem(history, @"Back", @selector(goBack:), @"[", cmd, self);
    AddItem(history, @"Forward", @selector(goForward:), @"]", cmd, self);

    NSMenu *bookmarks = AddSubmenu(main, @"Bookmarks");
    AddItem(bookmarks, @"Bookmark This Page", @selector(bookmark:), @"d", cmd, self);

    NSMenu *window = AddSubmenu(main, @"Window");
    AddItem(window, @"Downloads", @selector(toggleDownloads:), @"j", cmd | shift, self);
    // Cmd-J, the other shortcut for the same action, is handled by the chrome view and the popover
    // (a hidden menu item would not fire), so the menu lists the action once.
    [window addItem:NSMenuItem.separatorItem];
    AddItem(window, @"Minimize", @selector(performMiniaturize:), @"m", cmd, nil);
    AddItem(window, @"Zoom", @selector(performZoom:), @"", 0, nil);
    [window addItem:NSMenuItem.separatorItem];
    NSString *leftArrow = [NSString stringWithFormat:@"%C", (unichar)NSLeftArrowFunctionKey];
    NSString *rightArrow = [NSString stringWithFormat:@"%C", (unichar)NSRightArrowFunctionKey];
    AddItem(window, @"Select Previous Tab", @selector(selectPreviousTab:), leftArrow, cmd | opt, self);
    AddItem(window, @"Select Next Tab", @selector(selectNextTab:), rightArrow, cmd | opt, self);
    [window addItem:NSMenuItem.separatorItem];
    AddItem(window, @"Bring All to Front", @selector(arrangeInFront:), @"", 0, nil);
    NSApp.mainMenu = main;
    NSApp.windowsMenu = window;
}

- (BOOL)validateMenuItem:(NSMenuItem *)item {
    SEL action = item.action;
    if (action == @selector(goBack:)) return self.activeTab.historyIndex > 0;
    if (action == @selector(goForward:)) return self.activeTab.historyIndex + 1 < (NSInteger)self.activeTab.history.count;
    if (action == @selector(reload:)) return self.activeTab.url.length > 0;
    if (action == @selector(stopLoading:)) return self.activeTab.loading;
    if (action == @selector(bookmark:)) {
        item.title = [[[NSUserDefaults standardUserDefaults] stringArrayForKey:@"GustBookmarks"]
            containsObject:self.activeTab.url] ? @"Remove Bookmark" : @"Bookmark This Page";
        return self.activeTab.url.length > 0;
    }
    if (action == @selector(toggleDownloads:)) {
        item.title = self.chrome.downloadsPanelShown ? @"Hide Downloads" : @"Downloads";
        return YES;
    }
    if (action == @selector(reopenClosedTab:)) return self.closedTabURLs.count > 0;
    if (action == @selector(selectPreviousTab:) || action == @selector(selectNextTab:)) return self.tabs.count > 1;
    return YES;
}

#pragma mark - Downloads

static GustDownloadEntryState EntryStateForItem(GustDownloadItem *item) {
    switch (item.state) {
        case GustDownloadStateQueued: return GustDownloadEntryStateQueued;
        case GustDownloadStateDownloading: return GustDownloadEntryStateInProgress;
        case GustDownloadStatePaused: return GustDownloadEntryStatePaused;
        case GustDownloadStateCompleted: return GustDownloadEntryStateCompleted;
        case GustDownloadStateFailed: return GustDownloadEntryStateFailed;
        case GustDownloadStateCancelled: return GustDownloadEntryStateCancelled;
    }
    return GustDownloadEntryStateInProgress;
}

// Copies what the backend knows onto the chrome's model. Terminal states and progress go through
// the controller afterwards so its observers (the button ring, the rows, the toasts) hear about them.
static void SyncEntry(GustDownloadEntry *entry, GustDownloadItem *item) {
    // The manager clears the name when it discards a partial file (cancel). Keep the one the row
    // already showed instead of falling back to the last piece of the URL.
    if (item.filename.length || !entry.filename.length) entry.filename = item.filename ?: @"";
    entry.sourceURL = [NSURL URLWithString:item.URLString];
    entry.fileURL = item.destinationPath.length ? [NSURL fileURLWithPath:item.destinationPath] : nil;
    entry.dangerous = item.dangerous;
    entry.bytesReceived = item.receivedBytes;
    entry.bytesTotal = item.totalBytes;
    entry.bytesPerSecond = item.bytesPerSecond;
    entry.etaSeconds = item.etaSeconds;
}

- (void)connectDownloads {
    GustDownloadsController *controller = self.chrome.downloads;
    controller.delegate = self;
    GustDownloadManager *manager = [GustDownloadManager sharedManager];
    // A download that was running when Gust last quit comes back paused. Show those, so they can
    // be resumed or cancelled, without opening the popover. Finished ones are not listed again.
    BOOL opens = controller.opensPanelWhenAdded;
    controller.opensPanelWhenAdded = NO;
    for (GustDownloadItem *item in manager.downloads) {
        if (item.state == GustDownloadStatePaused) [self downloadsChanged:item kind:GustDownloadEventAdded];
    }
    controller.opensPanelWhenAdded = opens;
    __weak GustBrowser *weakSelf = self;
    manager.eventHandler = ^(GustDownloadItem *item, GustDownloadEventKind kind) {
        [weakSelf downloadsChanged:item kind:kind];
    };
    // From here on a navigation that answers with an attachment becomes a download.
    GustDownloadsEnableNavigationClaims();
}

// Runs on the main queue for every change in the manager's list.
- (void)downloadsChanged:(GustDownloadItem *)item kind:(GustDownloadEventKind)kind {
    GustDownloadsController *controller = self.chrome.downloads;
    NSString *identifier = item.identifier;
    if (kind == GustDownloadEventRemoved) {
        [controller removeDownload:identifier];
        return;
    }
    GustDownloadEntry *entry = [controller entryWithIdentifier:identifier];
    if (!entry) {
        if (item.state == GustDownloadStateCancelled) return;  // nothing worth showing
        entry = [[GustDownloadEntry alloc] init];
        entry.identifier = identifier;
        SyncEntry(entry, item);
        entry.state = EntryStateForItem(item);
        entry.errorMessage = item.error.length ? item.error : nil;
        [controller addDownload:entry];
        return;
    }
    GustDownloadEntryState before = entry.state;
    SyncEntry(entry, item);
    GustDownloadEntryState state = EntryStateForItem(item);
    if (state == before) {
        if (state == GustDownloadEntryStateFailed && item.error.length) entry.errorMessage = item.error;
        [controller updateDownload:identifier bytesReceived:item.receivedBytes total:item.totalBytes
                    bytesPerSecond:item.bytesPerSecond eta:item.etaSeconds];
        return;
    }
    switch (state) {
        case GustDownloadEntryStateCompleted:
            [controller finishDownload:identifier fileURL:entry.fileURL];
            break;
        case GustDownloadEntryStateFailed:
            [controller failDownload:identifier message:item.error.length ? item.error : @"Download failed"];
            break;
        case GustDownloadEntryStateCancelled:
            [controller markCancelled:identifier];
            break;
        default:
            [controller setDownload:identifier state:state];
            [controller updateDownload:identifier bytesReceived:item.receivedBytes total:item.totalBytes
                        bytesPerSecond:item.bytesPerSecond eta:item.etaSeconds];
            break;
    }
}

- (void)downloadsController:(GustDownloadsController *)controller didRequestCancel:(GustDownloadEntry *)entry {
    (void)controller;
    [[GustDownloadManager sharedManager] cancelDownload:entry.identifier];
}
- (void)downloadsController:(GustDownloadsController *)controller didRequestRetry:(GustDownloadEntry *)entry {
    (void)controller;
    [[GustDownloadManager sharedManager] retryDownload:entry.identifier];
}
- (void)downloadsController:(GustDownloadsController *)controller didRequestPause:(GustDownloadEntry *)entry {
    (void)controller;
    [[GustDownloadManager sharedManager] pauseDownload:entry.identifier];
}
- (void)downloadsController:(GustDownloadsController *)controller didRequestResume:(GustDownloadEntry *)entry {
    (void)controller;
    [[GustDownloadManager sharedManager] resumeDownload:entry.identifier];
}
- (void)downloadsController:(GustDownloadsController *)controller didRequestReveal:(GustDownloadEntry *)entry {
    (void)controller;
    [[GustDownloadManager sharedManager] revealDownloadInFinder:entry.identifier];
}
// The file stays on disk; only its row goes away.
- (void)downloadsController:(GustDownloadsController *)controller didRequestRemove:(GustDownloadEntry *)entry {
    if (![[GustDownloadManager sharedManager] removeDownload:entry.identifier trashFile:NO]) {
        [controller removeDownload:entry.identifier];
    }
}
- (void)downloadsControllerDidRequestClearFinished:(GustDownloadsController *)controller {
    (void)controller;
    [[GustDownloadManager sharedManager] clearFinished];
}
- (void)downloadsController:(GustDownloadsController *)controller didRequestOpen:(GustDownloadEntry *)entry {
    (void)controller;
    NSURL *file = entry.fileURL;
    if (!file || ![NSFileManager.defaultManager fileExistsAtPath:file.path]) {
        self.status.stringValue = @"That file is no longer there.";
        self.status.hidden = NO;
        return;
    }
    if (!entry.dangerous) {
        [NSWorkspace.sharedWorkspace openURL:file];
        return;
    }
    // Executable-like files get a question first. Cancel is the default answer.
    NSAlert *alert = [[NSAlert alloc] init];
    alert.alertStyle = NSAlertStyleWarning;
    alert.messageText = [NSString stringWithFormat:@"Open “%@”?", file.lastPathComponent];
    alert.informativeText = @"This kind of file can run code on your Mac. Open it only if you trust the "
                             "site it came from.";
    [alert addButtonWithTitle:@"Cancel"];
    [alert addButtonWithTitle:@"Show in Finder"];
    NSButton *openAnyway = [alert addButtonWithTitle:@"Open Anyway"];
    openAnyway.hasDestructiveAction = YES;
    void (^answer)(NSModalResponse) = ^(NSModalResponse response) {
        if (response == NSAlertThirdButtonReturn) [NSWorkspace.sharedWorkspace openURL:file];
        else if (response == NSAlertSecondButtonReturn) [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[file]];
    };
    if (self.window.isVisible) [alert beginSheetModalForWindow:self.window completionHandler:answer];
    else answer([alert runModal]);
}

- (NSString *)absoluteLink:(NSString *)link {
    return [[NSURL URLWithString:link relativeToURL:[NSURL URLWithString:self.page.url]] absoluteURL].absoluteString;
}

// Option-click and the link menu's "Download Linked File". Only HTTPS links are accepted, and the
// manager says why when it refuses one. The renderer does not report a link's `download`
// attribute, so that attribute is not honored; the server's Content-Disposition and the URL decide the name.
- (void)downloadLink:(NSString *)link {
    NSString *absolute = [self absoluteLink:link];
    NSError *error = nil;
    GustDownloadItem *item = absolute.length
        ? [[GustDownloadManager sharedManager] startDownloadWithURL:absolute suggestedName:nil error:&error]
        : nil;
    if (!item) {
        self.status.stringValue = error.localizedDescription ?: @"This link cannot be downloaded.";
        self.status.hidden = NO;
    }
}

- (NSMenu *)contextMenuForLink:(NSString *)link {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"Link"];
    NSMenuItem *open = [menu addItemWithTitle:@"Open Link" action:@selector(openLinkFromMenu:) keyEquivalent:@""];
    NSMenuItem *save = [menu addItemWithTitle:@"Download Linked File" action:@selector(downloadLinkFromMenu:) keyEquivalent:@""];
    NSMenuItem *copy = [menu addItemWithTitle:@"Copy Link" action:@selector(copyLinkFromMenu:) keyEquivalent:@""];
    for (NSMenuItem *item in @[open, save, copy]) { item.target = self; item.representedObject = link; }
    return menu;
}
- (void)openLinkFromMenu:(NSMenuItem *)item { [self openLink:item.representedObject]; }
- (void)downloadLinkFromMenu:(NSMenuItem *)item { [self downloadLink:item.representedObject]; }
- (void)copyLinkFromMenu:(NSMenuItem *)item {
    NSString *absolute = [self absoluteLink:item.representedObject];
    if (!absolute.length) return;
    [NSPasteboard.generalPasteboard clearContents];
    [NSPasteboard.generalPasteboard setString:absolute forType:NSPasteboardTypeString];
}

- (void)toggleDownloads:(id)sender {
    (void)sender;
    [self.chrome toggleDownloadsPanel];
}

// A navigation whose response became a download leaves no page behind. The tab goes back to the
// page it was showing (reloaded, since navigation clears it), or to an empty tab if it had none.
- (void)leaveDownloadNavigationInTab:(GustTab *)tab returnURL:(NSString *)returnURL title:(NSString *)returnTitle
                        historyIndex:(NSInteger)index history:(NSArray<NSString *> *)history {
    tab.loading = NO;
    tab.loadError = nil;
    if (history) {
        [tab.history setArray:history];
        tab.historyIndex = index;
    }
    if (returnURL.length) {
        tab.title = returnTitle;
        BOOL wasNavigatingHistory = self.navigatingHistory;
        self.navigatingHistory = YES;
        [self navigate:returnURL];
        self.navigatingHistory = wasNavigatingHistory;
        return;
    }
    tab.url = @"";
    tab.title = @"New Tab";
    tab.secureConnection = NO;
    if (tab == self.activeTab) {
        self.address.stringValue = @"";
        self.window.title = @"Gust";
        self.status.hidden = YES;
    }
    [self updateChrome];
}

- (void)applicationWillTerminate:(NSNotification *)notification {
    (void)notification;
    // Keep partial files and write the final list.
    [[GustDownloadManager sharedManager] invalidate];
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)application {
    (void)application;
    return YES;
}

- (void)openVideoURL:(id)sender {
    (void)sender;
    [self.window makeFirstResponder:self.canvas];
    ++self.pageInteraction;
    NSAlert *prompt = [[NSAlert alloc] init];
    prompt.messageText = @"Open Video URL";
    prompt.informativeText = @"Enter the HTTPS URL of a video or stream.";
    GustPillField *pill = [[GustPillField alloc] initWithFrame:NSMakeRect(0, 0, 360, 32)];
    pill.placeholder = @"https://";
    NSTextField *address = pill.textField;
    prompt.accessoryView = pill;
    [prompt addButtonWithTitle:@"Open"];
    [prompt addButtonWithTitle:@"Cancel"];
    prompt.window.initialFirstResponder = pill.textField;
    [prompt beginSheetModalForWindow:self.window completionHandler:^(NSModalResponse response) {
        if (response != NSAlertFirstButtonReturn) return;
        NSString *url = [address.stringValue stringByTrimmingCharactersInSet:
            NSCharacterSet.whitespaceAndNewlineCharacterSet];
        if (!GustOpenMediaURL(url)) {
            self.status.stringValue = @"Enter an HTTPS video URL without embedded credentials.";
            self.status.hidden = NO;
        }
    }];
}

- (void)windowDidChangeBackingProperties:(NSNotification *)notification {
    (void)notification;
    [self scheduleRender];
}

- (void)openAddress:(NSTextField *)sender {
    NSString *entered = [sender.stringValue stringByTrimmingCharactersInSet:
        NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (entered.length == 0) return;

    NSURLComponents *explicitURL = [NSURLComponents componentsWithString:entered];
    NSString *url;
    if ([entered rangeOfCharacterFromSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].location == NSNotFound) {
        NSURLComponents *hostURL = [NSURLComponents componentsWithString:[@"https://" stringByAppendingString:entered]];
        NSString *host = hostURL.host.lowercaseString;
        BOOL recognizableHost = [host containsString:@"."] || [host isEqualToString:@"localhost"] ||
            [host hasPrefix:@"["];
        if (recognizableHost && (explicitURL.scheme == nil || hostURL.port != nil)) {
            url = hostURL.URL.absoluteString;
        } else if (explicitURL.scheme || [entered containsString:@"://"]) {
            url = entered;
        }
    } else if ([entered containsString:@"://"]) {
        url = entered;
    }
    if (!url) {
        NSURLComponents *search = [NSURLComponents componentsWithString:@"https://www.google.com/search"];
        NSCharacterSet *unreserved = [NSCharacterSet characterSetWithCharactersInString:
            @"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~"];
        search.percentEncodedQueryItems = @[[NSURLQueryItem queryItemWithName:@"q"
            value:[entered stringByAddingPercentEncodingWithAllowedCharacters:unreserved]]];
        url = search.URL.absoluteString;
    }
    [self.window makeFirstResponder:self.canvas];
    [self navigate:url];
}

- (void)openLink:(NSString *)link {
    NSURL *absolute = [[NSURL URLWithString:link
        relativeToURL:[NSURL URLWithString:self.page.url]] absoluteURL];
    if (absolute.absoluteString) {
        [self navigate:absolute.absoluteString initiator:self.page.url];
    }
}

- (void)submitForm:(NSArray *)submission {
    if (submission.count < 2 || ![submission[0] isKindOfClass:NSString.class] ||
        ![submission[1] isKindOfClass:NSNumber.class]) return;

    NSURL *documentURL = [NSURL URLWithString:self.page.url];
    NSURL *action = [[NSURL URLWithString:submission[0] relativeToURL:documentURL] absoluteURL];
    if (self.page.restrictsForms || !sameHTTPSOrigin(documentURL, action)) {
        self.status.stringValue = @"This page’s form action is blocked.";
        self.status.hidden = NO;
        return;
    }

    NSMutableArray<NSString *> *pairs = [NSMutableArray array];
    for (NSUInteger index = 2; index < submission.count; index++) {
        NSArray *pair = submission[index];
        if (![pair isKindOfClass:NSArray.class] || pair.count != 2 ||
            ![pair[0] isKindOfClass:NSString.class] || ![pair[1] isKindOfClass:NSString.class]) return;
        [pairs addObject:[NSString stringWithFormat:@"%@=%@", encodeFormValue(pair[0]), encodeFormValue(pair[1])]];
    }
    NSString *body = [pairs componentsJoinedByString:@"&"];
    NSURLComponents *target = [NSURLComponents componentsWithURL:action resolvingAgainstBaseURL:YES];
    if ([submission[1] boolValue]) {
        [self navigate:target.URL.absoluteString postBody:body documentURL:documentURL.absoluteString];
    } else {
        target.percentEncodedQuery = body;
        [self navigate:target.URL.absoluteString initiator:documentURL.absoluteString];
    }
}

static NSRect inlineVideoRect(NSArray *entry) {
    if (![entry isKindOfClass:NSArray.class] || entry.count != 5) return NSZeroRect;
    for (NSUInteger index = 0; index < 4; index++) {
        if (![entry[index] isKindOfClass:NSNumber.class] || !isfinite([entry[index] doubleValue])) return NSZeroRect;
    }
    CGFloat width = [entry[2] doubleValue];
    CGFloat height = [entry[3] doubleValue];
    if (width <= 0 || height <= 0 || width > 4096 || height > 4096) return NSZeroRect;
    return NSMakeRect([entry[0] doubleValue], [entry[1] doubleValue], width, height);
}

- (void)stopInlineVideo {
    if (!self.inlineVideo) return;
    if (!self.inlineVideoPaused && !self.inlineVideoEnded) {
        [self updateVideoState:GustMediaEventPause time:self.inlineVideoTime duration:self.inlineVideoDuration];
    }
    ++self.inlineVideoGeneration;
    GustStopInlineMediaView(self.inlineVideo);
    self.inlineVideo = nil;
    self.inlineVideoMetadata = nil;
}

- (void)updateVideoState:(GustMediaEvent)event time:(double)time duration:(double)duration {
    if (!self.renderer || !self.inlineVideoMetadata) return;
    self.inlineVideoTime = time;
    self.inlineVideoDuration = duration;
    switch (event) {
        case GustMediaEventLoadedMetadata: self.inlineVideoReady = MAX(self.inlineVideoReady, 1); break;
        case GustMediaEventPlay: self.inlineVideoPaused = NO; self.inlineVideoEnded = NO; break;
        case GustMediaEventPlaying:
            self.inlineVideoPaused = NO;
            self.inlineVideoReady = MAX(self.inlineVideoReady, 3);
            break;
        case GustMediaEventPause: self.inlineVideoPaused = YES; break;
        case GustMediaEventEnded:
            self.inlineVideoEnded = YES;
            self.inlineVideoPaused = YES;
            self.inlineVideoNetwork = 1;
            break;
        case GustMediaEventError:
            self.inlineVideoPaused = YES;
            self.inlineVideoReady = 0;
            self.inlineVideoNetwork = 3;
            break;
        case GustMediaEventTimeUpdate: break;
    }
    uint64_t navigation = self.navigation;
    NSXPCConnection *connection = self.renderer;
    NSNumber *node = self.inlineVideoMetadata[0];
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) { (void)error; }];
    [remote videoEvent:navigation node:node.unsignedLongLongValue source:self.inlineVideoMetadata[1]
        kind:event time:time duration:duration
        paused:self.inlineVideoPaused ended:self.inlineVideoEnded ready:self.inlineVideoReady
        network:self.inlineVideoNetwork reply:^(BOOL changed) {
            if (!changed) return;
            dispatch_async(dispatch_get_main_queue(), ^{
                if (navigation == self.navigation && connection == self.renderer) [self scheduleRender];
            });
        }];
}

- (void)updateInlineVideo {
    if (!self.inlineVideo) return;
    for (NSArray *entry in self.canvas.links) {
        NSRect frame = inlineVideoRect(entry);
        if (!NSIsEmptyRect(frame) && [entry[4] isEqual:self.inlineVideoMetadata]) {
            self.inlineVideo.frame = frame;
            return;
        }
    }
    [self stopInlineVideo];
}

- (void)startInlineVideo:(NSArray *)metadata source:(NSURL *)source data:(NSData *)data {
    [self stopInlineVideo];
    uint64_t generation = ++self.inlineVideoGeneration;
    self.inlineVideoTime = 0;
    self.inlineVideoDuration = NAN;
    self.inlineVideoPaused = YES;
    self.inlineVideoEnded = NO;
    self.inlineVideoReady = 0;
    self.inlineVideoNetwork = 2;
    __weak GustBrowser *weakSelf = self;
    GustMediaUpdate update = ^(GustMediaEvent event, double time, double duration) {
        GustBrowser *browser = weakSelf;
        if (browser && browser.inlineVideoGeneration == generation) {
            [browser updateVideoState:event time:time duration:duration];
        }
    };
    BOOL muted = [metadata[2] boolValue];
    BOOL controls = [metadata[3] boolValue];
    self.inlineVideo = data ? GustMakeInlineMediaViewWithData(data, muted, controls, update) :
        GustMakeInlineMediaViewWithUpdates(source.absoluteString, muted, controls, update);
    if (!self.inlineVideo) return;
    self.inlineVideoMetadata = metadata;
    [self updateInlineVideo];
    if (self.inlineVideo) [self.canvas addSubview:self.inlineVideo];
    [self render:++self.renderTicket];
}

- (void)playInlineVideo:(NSArray *)entry {
    NSRect frame = inlineVideoRect(entry);
    if (NSIsEmptyRect(frame) || !self.page) return;
    NSArray *metadata = entry[4];
    if (![metadata isKindOfClass:NSArray.class] || metadata.count != 4 ||
        ![metadata[0] isKindOfClass:NSNumber.class] || ![metadata[1] isKindOfClass:NSString.class] ||
        ![metadata[2] isKindOfClass:NSNumber.class] || ![metadata[3] isKindOfClass:NSNumber.class]) return;
    NSString *reference = metadata[1];
    BOOL buffered = [reference hasPrefix:@"gust-media:"];
    NSURL *page = [NSURL URLWithString:self.page.url];
    NSURL *source = buffered ? nil : [[NSURL URLWithString:reference relativeToURL:page] absoluteURL];
    if (self.page.restrictsMedia || (!buffered && !sameHTTPSOrigin(page, source))) {
        self.status.stringValue = @"This page’s video source is unsupported.";
        self.status.hidden = NO;
        return;
    }
    uint64_t navigation = self.navigation;
    uint64_t selection = self.tabSelection;
    uint64_t interaction = ++self.pageInteraction;
    NSXPCConnection *connection = self.renderer;
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) { (void)error; }];
    [remote clickDocument:navigation node:[metadata[0] unsignedLongLongValue] trusted:YES
        reply:^(BOOL prevented, NSString *value, BOOL password, NSArray *form) {
            (void)value; (void)password; (void)form;
            dispatch_async(dispatch_get_main_queue(), ^{
                if (prevented || navigation != self.navigation || selection != self.tabSelection ||
                    interaction != self.pageInteraction || connection != self.renderer) return;
                if (!buffered) {
                    [self startInlineVideo:metadata source:source data:nil];
                    return;
                }
                [remote bufferedVideo:navigation node:[metadata[0] unsignedLongLongValue] key:reference
                    reply:^(NSData *bytes) {
                        dispatch_async(dispatch_get_main_queue(), ^{
                            if (navigation != self.navigation || selection != self.tabSelection ||
                                interaction != self.pageInteraction || connection != self.renderer ||
                                bytes.length == 0 || bytes.length > 32 * 1024 * 1024) return;
                            [self startInlineVideo:metadata source:nil data:bytes];
                        });
                    }];
            });
        }];
}

- (void)positionFormEditor {
    if (!self.formEditor) return;
    NSRect frame = NSZeroRect;
    for (NSArray *entry in self.canvas.links) {
        if (entry.count == 5 && [entry[4] isEqual:self.formNode]) {
            frame = NSMakeRect([entry[0] doubleValue], [entry[1] doubleValue],
                               [entry[2] doubleValue], [entry[3] doubleValue]);
        }
    }
    frame = NSIntersectionRect(frame, self.canvas.bounds);
    if (NSIsEmptyRect(frame)) {
        [self.window makeFirstResponder:self.canvas];
        return;
    }
    self.formEditor.frame = [self.canvas convertRect:frame toView:self.window.contentView];
}

- (void)editFormNode:(NSNumber *)node value:(NSString *)value password:(BOOL)password {
    if (self.window.firstResponder != self.canvas) return;
    NSTextField *editor = GustMakePageFieldEditor(password);
    editor.delegate = self;
    editor.stringValue = value;
    self.formEditor = editor;
    self.formNode = node;
    [self positionFormEditor];
    if (NSIsEmptyRect(editor.frame)) {
        self.formEditor = nil;
        self.formNode = nil;
        return;
    }
    [self.window.contentView addSubview:editor positioned:NSWindowAbove relativeTo:self.canvas];
    [self.window makeFirstResponder:editor];
    [editor.currentEditor setSelectedRange:NSMakeRange(value.length, 0)];
}

- (void)finishFormEditorSubmitting:(BOOL)submit discard:(BOOL)discard {
    NSTextField *editor = self.formEditor;
    NSNumber *node = self.formNode;
    if (!editor) return;
    NSString *value = discard ? nil : (editor.currentEditor.string ?: editor.stringValue);
    self.formEditor = nil;
    self.formNode = nil;
    editor.delegate = nil;
    [editor abortEditing];
    editor.stringValue = @"";
    [editor removeFromSuperview];

    NSXPCConnection *connection = self.renderer;
    if (!connection || discard) return;
    GustTab *tab = self.activeTab;
    uint64_t navigation = self.navigation;
    uint64_t interaction = self.pageInteraction;
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
        (void)error;
        dispatch_async(dispatch_get_main_queue(), ^{ [self recoverRenderer:connection tab:tab]; });
    }];
    [remote endFormInput:navigation node:node.unsignedLongLongValue value:value submit:submit
        reply:^(NSArray *submission) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (tab != self.activeTab || navigation != self.navigation || self.renderer != connection ||
                interaction != self.pageInteraction) return;
            if (submission) [self submitForm:submission];
            else [self render:++self.renderTicket];
        });
    }];
}

- (void)controlTextDidEndEditing:(NSNotification *)notification {
    if (notification.object == self.formEditor) {
        [self finishFormEditorSubmitting:NO discard:NO];
    }
}

- (BOOL)control:(NSControl *)control textView:(NSTextView *)textView
    doCommandBySelector:(SEL)command {
    (void)textView;
    if (control != self.formEditor) return NO;
    if (command == @selector(insertNewline:) || command == @selector(cancelOperation:)) {
        BOOL submit = command == @selector(insertNewline:);
        [self finishFormEditorSubmitting:submit discard:!submit];
        [self.window makeFirstResponder:self.canvas];
        return YES;
    }
    return NO;
}

- (void)clickElement:(NSNumber *)element defaultLink:(NSString *)href {
    uint64_t interaction = ++self.pageInteraction;
    if (!element) {
        if (href.length) [self openLink:href];
        else [self scheduleRender];
        return;
    }
    NSXPCConnection *connection = self.renderer;
    if (!connection) return;
    GustTab *tab = self.activeTab;
    uint64_t clickStart = nowNS();
    uint64_t navigation = self.navigation;
    uint64_t selection = self.tabSelection;
    void (^complete)(BOOL, NSString *, BOOL, NSArray *) =
        ^(BOOL prevented, NSString *value, BOOL password, NSArray *submission) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (navigation != self.navigation || selection != self.tabSelection ||
                self.renderer != connection || interaction != self.pageInteraction) {
                return;
            }
            if (!prevented && href.length) {
                [self openLink:href];
            } else {
                if (value) [self editFormNode:element value:value password:password];
                if (submission) {
                    [self submitForm:submission];
                    return;
                }
                self.pendingClickStart = clickStart;
                [self render:++self.renderTicket];
            }
        });
    };
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
        (void)error;
        dispatch_async(dispatch_get_main_queue(), ^{ [self recoverRenderer:connection tab:tab]; });
    }];
    [remote clickDocument:navigation node:element.unsignedLongLongValue trusted:YES reply:complete];
}

- (void)navigate:(NSString *)url {
    [self navigate:url postBody:nil documentURL:nil initiator:nil];
}

// A navigation started by the page at `initiator` (a followed link or a GET form).
- (void)navigate:(NSString *)url initiator:(NSString *)initiator {
    [self navigate:url postBody:nil documentURL:nil initiator:initiator];
}

- (void)navigate:(NSString *)url postBody:(NSString *)postBody documentURL:(NSString *)documentURL {
    [self navigate:url postBody:postBody documentURL:documentURL initiator:nil];
}

- (void)navigate:(NSString *)url
        postBody:(NSString *)postBody
     documentURL:(NSString *)documentURL
       initiator:(NSString *)initiator {
    NSURL *requestedURL = [NSURL URLWithString:url];
    if (![requestedURL.scheme.lowercaseString isEqualToString:@"https"] || !requestedURL.host.length) {
        self.status.stringValue = @"Gust currently opens HTTPS pages.";
        self.status.hidden = NO;
        return;
    }
    [self.window makeFirstResponder:self.canvas];
    [self stopInlineVideo];
    // What to put back when this navigation turns out to be a download.
    NSString *returnURL = self.activeTab.url;
    NSString *returnTitle = self.activeTab.title;
    NSInteger returnIndex = self.activeTab.historyIndex;
    NSArray<NSString *> *returnHistory = self.navigatingHistory ? nil : [self.activeTab.history copy];
    if (!self.navigatingHistory) {
        while ((NSInteger)self.activeTab.history.count > self.activeTab.historyIndex + 1)
            [self.activeTab.history removeLastObject];
        [self.activeTab.history addObject:url];
        self.activeTab.historyIndex = (NSInteger)self.activeTab.history.count - 1;
    }
    GustTab *tab = self.activeTab;
    [tab cancelResourceRequests];
    [tab cancelPageSockets];
    [tab cancelModuleImports];
    tab.url = url;
    tab.title = @"Loading…";
    tab.loading = YES;
    tab.loadError = nil;
    tab.secureConnection = NO;
    tab.retriedRenderer = NO;
    [self updateChrome];
    uint64_t navigation = ++self.nextNavigation;
    tab.navigation = self.navigation = navigation;
    ++self.renderTicket;
    tab.navigationStart = self.navigationStart = nowNS();
    self.scrollY = 0;
    self.scrollPending = NO;
    self.scrollFrameReady = NO;
    self.contentHeight = 0;
    self.pendingClickStart = 0;
    self.paintedClickStart = 0;
    tab.page = self.page = nil;
    [self.canvas setFrameImage:NULL scale:1.0];
    self.metal.layer.hidden = YES;
    self.canvas.links = nil;
    [self.canvas setNeedsDisplay:YES];
    self.address.stringValue = url;
    self.window.title = @"Gust";
    self.status.stringValue = @"Loading…";
    self.status.hidden = YES;

    GustEarlyLoad *early = self.earlyLoad;
    self.earlyLoad = nil;
    if (postBody || initiator.length != 0 || ![early.url isEqualToString:url]) early = nil;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        GustPage *page;
        if (early) {
            page = [early wait];
        } else {
            page = [[GustPage alloc] init];
            if (postBody) {
                gust_rust_post_form(url.UTF8String, documentURL.UTF8String, postBody.UTF8String,
                                    (__bridge void *)page);
            } else if (initiator.length != 0) {
                gust_rust_load_from(url.UTF8String, initiator.UTF8String, (__bridge void *)page);
            } else {
                gust_rust_load(url.UTF8String, (__bridge void *)page);
            }
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            if (navigation != tab.navigation || ![self.tabs containsObject:tab]) {
                return;
            }
            if ([page.error containsString:GustDownloadHandedOffMessage]) {
                // The response was an attachment or a file Gust cannot show. The downloads manager
                // owns it now, so put the tab back the way it was before this click.
                [self leaveDownloadNavigationInTab:tab returnURL:returnURL title:returnTitle
                                      historyIndex:returnIndex history:returnHistory];
                return;
            }
            if (page.error || !page.body) {
                tab.loadError = page.error ?: @"The request returned no page.";
            } else if (page.contentType.length &&
                ![page.contentType.lowercaseString hasPrefix:@"text/html"] &&
                ![page.contentType.lowercaseString hasPrefix:@"application/xhtml+xml"]) {
                tab.loadError = @"This response is not an HTML document.";
            }
            if (tab.loadError) {
                tab.title = tab.url;
                tab.loading = NO;
                [self updateChrome];
                if (tab == self.activeTab) {
                    self.status.stringValue = tab.loadError;
                    self.status.hidden = NO;
                }
                return;
            }
            tab.url = page.url.length ? page.url : url;
            NSURL *responseURL = [NSURL URLWithString:page.url];
            tab.secureConnection = page.status >= 100 && responseURL.host.length > 0 &&
                [responseURL.scheme.lowercaseString isEqualToString:@"https"];
            if (tab == self.activeTab && !self.address.currentEditor) {
                self.address.stringValue = tab.url;
            }
            if (tab.historyIndex >= 0) tab.history[tab.historyIndex] = tab.url;
            [self updateChrome];
            [self preparePage:page tab:tab navigation:navigation];
        });
    });
}

- (void)scrollBy:(CGFloat)delta {
    CGFloat maximum = fmax(0, self.contentHeight - self.canvas.bounds.size.height);
    CGFloat next = fmin(maximum, fmax(0, self.scrollY + delta));
    if (next != self.scrollY) {
        self.scrollY = next;
        self.scrollPending = YES;
        [self scheduleScrollRender];
    }
}

- (void)scheduleScrollRender {
    if (self.scrollRenderScheduled || !self.scrollPending || !self.page ||
        self.renderingTicket == self.renderTicket) return;

    // Keep one scroll render in flight. New input updates the next request without
    // invalidating the frame the renderer has already started.
    self.scrollRenderScheduled = YES;
    // The hop to the next run-loop turn lets events already queued update scrollY first; a fixed
    // 8 ms wait added its full length to every key press and wheel tick.
    dispatch_async(dispatch_get_main_queue(), ^{
        self.scrollRenderScheduled = NO;
        if (self.scrollPending && self.page && self.renderingTicket != self.renderTicket) {
            [self render:++self.renderTicket];
        }
    });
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

- (NSXPCConnection *)rendererForTab:(GustTab *)tab {
    if (!tab.renderer) {
        NSXPCConnection *connection = rendererConnection();
        __weak GustBrowser *weakSelf = self;
        __weak NSXPCConnection *weakConnection = connection;
        __weak GustTab *weakTab = tab;
        void (^rendererStopped)(void) = ^{
            dispatch_async(dispatch_get_main_queue(), ^{
                GustBrowser *browser = weakSelf;
                GustTab *owner = weakTab;
                NSXPCConnection *stopped = weakConnection;
                if (stopped) [browser recoverRenderer:stopped tab:owner];
            });
        };
        connection.interruptionHandler = rendererStopped;
        connection.invalidationHandler = rendererStopped;
        tab.renderer = connection;
        [connection resume];
    }
    if (self.activeTab == tab) self.renderer = tab.renderer;
    return tab.renderer;
}

// Launches the tab's sandboxed renderer and warms its text stack while the caller does other work
// (the first request is on the network, or the person is still typing an address).
- (void)warmRendererForTab:(GustTab *)tab {
    NSXPCConnection *connection = [self rendererForTab:tab];
    [[connection remoteObjectProxyWithErrorHandler:^(NSError *error) { (void)error; }]
        warmUpWithReply:^{}];
}

- (void)discardRenderer:(NSXPCConnection *)connection tab:(GustTab *)tab {
    if (tab.renderer == connection) {
        tab.renderer = nil;
        [tab cancelPageSockets];
        [tab cancelModuleImports];
        [tab cancelScriptFetches];
    }
    if (self.activeTab == tab && self.renderer == connection) {
        self.renderer = nil;
        [self stopInlineVideo];
        [self finishFormEditorSubmitting:NO discard:YES];
        self.canvas.links = nil;
    }
    [connection invalidate];
}

- (void)finishModuleImport:(NSNumber *)request graph:(NSArray *)graph error:(NSString *)error
                       tab:(GustTab *)tab navigation:(uint64_t)navigation
                connection:(NSXPCConnection *)connection {
    if (!tab.page || !connection || tab.navigation != navigation || tab.renderer != connection) return;
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *failure) {
        (void)failure;
        dispatch_async(dispatch_get_main_queue(), ^{ [self recoverRenderer:connection tab:tab]; });
    }];
    [remote completeModuleImport:navigation request:request.unsignedIntValue graph:graph error:error
        reply:^(BOOL accepted, NSArray *commands) {
        if (!accepted) return;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (tab.navigation != navigation || tab.renderer != connection) return;
            [self consumePageCommands:commands tab:tab navigation:navigation connection:connection];
            if (self.activeTab == tab) [self scheduleRender];
        });
    }];
}

- (void)handleModuleImports:(NSArray *)commands tab:(GustTab *)tab navigation:(uint64_t)navigation
                 connection:(NSXPCConnection *)connection {
    if (![commands isKindOfClass:NSArray.class] || commands.count > maxModuleImportBatch || !tab.page ||
        !connection || tab.navigation != navigation || tab.renderer != connection) return;
    if (!tab.moduleImports) tab.moduleImports = [NSMutableDictionary dictionary];
    for (NSArray *command in commands) {
        if (![command isKindOfClass:NSArray.class] || command.count != 3 ||
            ![command[0] isKindOfClass:NSNumber.class] ||
            ![command[1] isKindOfClass:NSString.class] ||
            ![command[2] isKindOfClass:NSString.class]) continue;
        NSNumber *request = command[0];
        if (![request isEqualToNumber:@(request.unsignedIntValue)] || tab.moduleImports[request]) continue;
        NSString *referrer = command[1];
        NSString *specifier = command[2];
        NSString *failure = nil;
        if (tab.page.restrictsScripts) {
            failure = @"Dynamic module import is blocked by the document’s script policy";
        } else if (tab.moduleImportCount >= maxDocumentModuleImports) {
            failure = @"Dynamic module import limit exceeded";
        } else if ([referrer lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > 8192 ||
                   [specifier lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > 8192 || !specifier.length) {
            failure = @"Unsupported or invalid module URL";
        }
        if (failure) {
            [self finishModuleImport:request graph:nil error:failure tab:tab navigation:navigation
                          connection:connection];
            continue;
        }
        tab.moduleImportCount++;
        NSString *documentURL = tab.page.url;
        __weak GustBrowser *weakSelf = self;
        __weak GustTab *weakTab = tab;
        __weak NSXPCConnection *weakConnection = connection;
        NSBlockOperation *operation = [[NSBlockOperation alloc] init];
        __weak NSOperation *weakOperation = operation;
        [operation addExecutionBlock:^{
            NSError *error = nil;
            NSArray *graph = GustLoadDynamicModuleGraph(documentURL, referrer, specifier, ^BOOL{
                NSOperation *active = weakOperation;
                return !active || active.cancelled;
            }, &error);
            dispatch_async(dispatch_get_main_queue(), ^{
                GustTab *owner = weakTab;
                NSXPCConnection *active = weakConnection;
                NSOperation *finished = weakOperation;
                if (!finished || finished.cancelled || owner.moduleImports[request] != finished) return;
                [owner.moduleImports removeObjectForKey:request];
                [weakSelf finishModuleImport:request graph:graph error:error.localizedDescription
                                         tab:owner navigation:navigation connection:active];
            });
        }];
        tab.moduleImports[request] = operation;
        [ResourceQueue() addOperation:operation];
    }
}

// With GUST_TIMING set, prints what a page's scripts reported: policy refusals ("Refused to ...")
// and the first missing Web API or uncaught error, one line each, so a window-mode load shows
// where a page stopped instead of only that it rendered.
- (void)reportScriptErrors:(NSArray *)errors tab:(GustTab *)tab navigation:(uint64_t)navigation {
    if (!self.timing || ![errors isKindOfClass:NSArray.class] || tab.navigation != navigation) return;
    for (NSString *error in errors) {
        if (![error isKindOfClass:NSString.class]) continue;
        BOOL policy = [error hasPrefix:@"Refused to "] || [error hasPrefix:@"Failed to find a valid digest"];
        fprintf(stderr, "GUST_SCRIPT %s %s\n", policy ? "policy" : "error", error.UTF8String);
    }
}

- (void)finishInsertedScript:(NSNumber *)token source:(NSString *)source url:(NSString *)url
                       error:(NSString *)error tab:(GustTab *)tab navigation:(uint64_t)navigation
                  connection:(NSXPCConnection *)connection {
    if (!tab.page || !connection || tab.navigation != navigation || tab.renderer != connection) return;
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *failure) {
        (void)failure;
        dispatch_async(dispatch_get_main_queue(), ^{ [self recoverRenderer:connection tab:tab]; });
    }];
    [remote completeInsertedScript:navigation token:token.unsignedIntValue source:source ?: @"" url:url ?: @""
        error:error ?: @"" reply:^(BOOL accepted, NSArray *commands) {
        if (!accepted) return;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (tab.navigation != navigation || tab.renderer != connection) return;
            [self consumePageCommands:commands tab:tab navigation:navigation connection:connection];
            if (self.activeTab == tab) [self scheduleRender];
        });
    }];
}

// Scripts the page inserted at run time. The renderer already checked each URL against the
// document's policy; the browser still applies the loader's rules (HTTPS, no private network for a
// public page, size and time limits, JavaScript content type, CORS for crossorigin) and a
// per-document count, then answers over XPC.
- (void)handleScriptFetches:(NSArray *)fetches tab:(GustTab *)tab navigation:(uint64_t)navigation
                 connection:(NSXPCConnection *)connection {
    if (![fetches isKindOfClass:NSArray.class] || fetches.count > maxScriptFetchBatch || !tab.page ||
        !connection || tab.navigation != navigation || tab.renderer != connection) return;
    if (!tab.scriptFetches) tab.scriptFetches = [NSMutableDictionary dictionary];
    for (NSArray *fetch in fetches) {
        if (![fetch isKindOfClass:NSArray.class] || fetch.count != 3 ||
            ![fetch[0] isKindOfClass:NSNumber.class] || ![fetch[1] isKindOfClass:NSString.class] ||
            ![fetch[2] isKindOfClass:NSNumber.class]) continue;
        NSNumber *token = fetch[0];
        if (![token isEqualToNumber:@(token.unsignedIntValue)] || tab.scriptFetches[token]) continue;
        NSString *address = fetch[1];
        NSUInteger cors = [fetch[2] unsignedIntegerValue];
        NSData *src = [address dataUsingEncoding:NSUTF8StringEncoding];
        NSString *failure = nil;
        if (tab.page.restrictsScripts) {
            failure = @"Scripts are blocked by the document’s policy";
        } else if (tab.scriptFetchCount >= maxDocumentInsertedScripts) {
            failure = @"Too many scripts were inserted into the document";
        } else if (src.length == 0 || src.length > 8192 || cors > 2) {
            failure = @"Unsupported or invalid script URL";
        }
        if (failure) {
            [self finishInsertedScript:token source:nil url:nil error:failure tab:tab navigation:navigation
                            connection:connection];
            continue;
        }
        tab.scriptFetchCount++;
        NSString *documentURL = tab.page.url;
        __weak GustBrowser *weakSelf = self;
        __weak GustTab *weakTab = tab;
        __weak NSXPCConnection *weakConnection = connection;
        NSBlockOperation *operation = [[NSBlockOperation alloc] init];
        __weak NSOperation *weakOperation = operation;
        [operation addExecutionBlock:^{
            GustResourceResponse *response = [[GustResourceResponse alloc] init];
            gust_rust_fetch_resource(documentURL.UTF8String, src.bytes, src.length, false, (uint8_t)cors,
                                     (__bridge void *)response);
            dispatch_async(dispatch_get_main_queue(), ^{
                GustTab *owner = weakTab;
                NSOperation *finished = weakOperation;
                if (!finished || finished.cancelled || owner.scriptFetches[token] != finished) return;
                [owner.scriptFetches removeObjectForKey:token];
                [weakSelf finishInsertedScript:token source:response.source url:response.url
                                         error:response.source ? nil : (response.error ?: @"The script could not be loaded")
                                           tab:owner navigation:navigation connection:weakConnection];
            });
        }];
        tab.scriptFetches[token] = operation;
        [ResourceQueue() addOperation:operation];
    }
}

// document.cookie assignments from the renderer. The jar applies the full cookie rules to each
// one for the document's own URL, so a compromised renderer can do no more than the page's script.
- (void)handleCookieWrites:(NSArray *)writes tab:(GustTab *)tab navigation:(uint64_t)navigation
                connection:(NSXPCConnection *)connection {
    if (![writes isKindOfClass:NSArray.class] || writes.count > maxCookieWritesPerReply || !tab.page ||
        tab.navigation != navigation || tab.renderer != connection) return;
    NSURL *documentURL = [NSURL URLWithString:tab.page.url];
    if (![documentURL.scheme.lowercaseString isEqualToString:@"https"] || documentURL.host.length == 0) return;
    for (NSString *assignment in writes) {
        if (![assignment isKindOfClass:NSString.class] || assignment.length > 8192) continue;
        gust_rust_set_document_cookie(tab.page.url.UTF8String, assignment.UTF8String);
    }
}

- (NSArray *)consumePageCommands:(NSArray *)rows tab:(GustTab *)tab navigation:(uint64_t)navigation
                       connection:(NSXPCConnection *)connection {
    NSUInteger count = rows.count;
    while (count) {
        NSArray *tail = rows[count - 1];
        if (![tail isKindOfClass:NSArray.class] || tail.count != 2) break;
        if ([tail[0] isEqual:@"module"]) {
            [self handleModuleImports:tail[1] tab:tab navigation:navigation connection:connection];
        } else if ([tail[0] isEqual:@"errors"]) {
            [self reportScriptErrors:tail[1] tab:tab navigation:navigation];
        } else if ([tail[0] isEqual:@"script"]) {
            [self handleScriptFetches:tail[1] tab:tab navigation:navigation connection:connection];
        } else if ([tail[0] isEqual:@"socket"]) {
            [self handleSocketCommands:tail[1] tab:tab navigation:navigation connection:connection];
        } else if ([tail[0] isEqual:@"cookie"]) {
            [self handleCookieWrites:tail[1] tab:tab navigation:navigation connection:connection];
        } else {
            break;
        }
        count--;
    }
    return count == rows.count ? rows : [rows subarrayWithRange:NSMakeRange(0, count)];
}

- (void)sendSocketEvent:(NSUInteger)kind text:(NSString *)text code:(NSUInteger)code clean:(BOOL)clean
                   key:(NSNumber *)key tab:(GustTab *)tab navigation:(uint64_t)navigation
            connection:(NSXPCConnection *)connection {
    if (tab.navigation != navigation || tab.renderer != connection) return;
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
        (void)error;
        dispatch_async(dispatch_get_main_queue(), ^{ [self recoverRenderer:connection tab:tab]; });
    }];
    [remote socketEvent:navigation socket:key.unsignedIntValue kind:(uint8_t)kind text:text
        code:(uint16_t)code clean:clean reply:^(NSArray *commands) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (tab.navigation != navigation || tab.renderer != connection) return;
                NSArray *sockets = [self consumePageCommands:commands tab:tab navigation:navigation
                                                   connection:connection];
                [self handleSocketCommands:sockets tab:tab navigation:navigation connection:connection];
                if (kind <= 1) [tab.pageSockets[key] resumeMessages];
                if (self.socketPaintNavigation != navigation && self.activeTab == tab) {
                    self.socketPaintNavigation = navigation;
                    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 16 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                        if (self.socketPaintNavigation != navigation) return;
                        self.socketPaintNavigation = 0;
                        if (self.activeTab == tab && self.navigation == navigation && self.renderer == connection) {
                            [self render:++self.renderTicket];
                        }
                    });
                }
            });
        }];
}

- (void)handleSocketCommands:(NSArray *)commands tab:(GustTab *)tab navigation:(uint64_t)navigation
                  connection:(NSXPCConnection *)connection {
    if (![commands isKindOfClass:NSArray.class] || commands.count > 32 || !tab.page ||
        tab.navigation != navigation || tab.renderer != connection) return;
    if (!tab.pageSockets) tab.pageSockets = [NSMutableDictionary dictionary];
    for (NSArray *command in commands) {
        if (![command isKindOfClass:NSArray.class] || command.count != 4 ||
            ![command[0] isKindOfClass:NSNumber.class] || ![command[1] isKindOfClass:NSNumber.class] ||
            ![command[2] isKindOfClass:NSString.class] || ![command[3] isKindOfClass:NSNumber.class]) continue;
        NSNumber *key = command[1];
        NSString *text = command[2];
        if (key.unsignedLongLongValue > UINT32_MAX) continue;
        GustPageSocket *existing = tab.pageSockets[key];
        switch ([command[0] unsignedIntegerValue]) {
            case 0: {
                if (existing) break;
                NSURLComponents *endpoint = text.length <= 8192 ? [NSURLComponents componentsWithString:text] : nil;
                NSURL *socketURL = [endpoint.scheme.lowercaseString isEqualToString:@"wss"] &&
                    endpoint.fragment == nil && endpoint.user == nil && endpoint.password == nil ? endpoint.URL : nil;
                endpoint.scheme = @"https";
                NSURL *documentURL = [NSURL URLWithString:tab.page.url];
                if (tab.page.restrictsSockets || !socketURL ||
                    !sameHTTPSOrigin(documentURL, endpoint.URL) || tab.pageSockets.count >= 4) {
                    [self sendSocketEvent:2 text:@"" code:0 clean:NO key:key tab:tab navigation:navigation connection:connection];
                    [self sendSocketEvent:3 text:@"" code:1006 clean:NO key:key tab:tab navigation:navigation connection:connection];
                    break;
                }
                NSURLComponents *origin = [NSURLComponents componentsWithURL:documentURL resolvingAgainstBaseURL:YES];
                origin.path = @"";
                origin.query = nil;
                origin.fragment = nil;
                if ([origin.port isEqual:@443]) origin.port = nil;
                __weak GustBrowser *weakSelf = self;
                __weak GustTab *weakTab = tab;
                __weak NSXPCConnection *weakConnection = connection;
                tab.pageSockets[key] = [[GustPageSocket alloc] initWithURL:socketURL origin:origin.string
                    event:^(NSUInteger kind, NSString *message, NSUInteger code, BOOL clean) {
                        GustTab *owner = weakTab;
                        NSXPCConnection *active = weakConnection;
                        if (!owner.pageSockets[key] || owner.navigation != navigation || owner.renderer != active) return;
                        if (kind == 3) [owner.pageSockets removeObjectForKey:key];
                        [weakSelf sendSocketEvent:kind text:message code:code clean:clean key:key tab:owner
                                      navigation:navigation connection:active];
                    }];
                break;
            }
            case 1: [existing sendText:text]; break;
            case 2: [existing closeWithCode:[command[3] unsignedIntegerValue] reason:text]; break;
            default: break;
        }
    }
}

- (void)recoverRenderer:(NSXPCConnection *)connection tab:(GustTab *)tab {
    if (tab.renderer != connection) return;
    [self discardRenderer:connection tab:tab];
    if (self.activeTab == tab && tab.page && !tab.retriedRenderer) {
        tab.retriedRenderer = YES;
        [self render:++self.renderTicket];
    }
}

- (void)showPage:(GustPage *)page tab:(GustTab *)tab navigation:(uint64_t)navigation {
    if (tab.navigation != navigation || ![self.tabs containsObject:tab]) return;
    tab.page = page;
    tab.loading = NO;
    [self updateChrome];
    if (tab == self.activeTab) {
        self.page = page;
        [self render:self.renderTicket];
    }
}

- (void)preparePage:(GustPage *)page tab:(GustTab *)tab navigation:(uint64_t)navigation {
    if ((page.restrictsScripts && page.restrictsStyles) ||
        !gust_rust_might_request_resources(page.body.bytes, page.body.length)) {
        [self showPage:page tab:tab navigation:navigation];
        return;
    }

    NSXPCConnection *connection = [self rendererForTab:tab];
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
        (void)error;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (tab.navigation != navigation || ![self.tabs containsObject:tab]) return;
            [self discardRenderer:connection tab:tab];
            if (tab.retriedRenderer) {
                [self showPage:page tab:tab navigation:navigation];
            } else {
                tab.retriedRenderer = YES;
                [self preparePage:page tab:tab navigation:navigation];
            }
        });
    }];
    [remote prepareHTML:page.body documentID:navigation documentURL:page.url csp:page.csp
        cookies:GustDocumentCookies(page.url)
        scriptsAllowed:!page.restrictsScripts
        stylesAllowed:!page.restrictsStyles reply:^(NSArray *requests, NSString *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (tab.navigation != navigation || ![self.tabs containsObject:tab]) {
                return;
            }
            if (error || requests.count == 0 || requests.count > maxExternalResources) {
                [self showPage:page tab:tab navigation:navigation];
                return;
            }
            uint64_t started = nowNS();
            dispatch_group_t pending = dispatch_group_create();
            NSMutableDictionary<NSNumber *, NSArray *> *sources = [NSMutableDictionary dictionary];
            NSMutableArray<NSOperation *> *operations = [NSMutableArray array];
            __block NSUInteger fetchedBytes = 0;
            for (NSArray *entry in requests) {
                if (!IsResourceEntry(entry)) continue;
                NSUInteger kind = [entry[1] unsignedIntegerValue];
                if (kind > 5) continue;
                // 4 and 5 are crossorigin scripts; the renderer is told they are plain scripts.
                uint8_t cors = kind == 4 ? 1 : (kind == 5 ? 2 : 0);
                if (cors) kind = 0;
                NSData *src = [entry[2] dataUsingEncoding:NSUTF8StringEncoding];
                if (src.length == 0 || src.length > (kind == 3 ? 256 * 1024 : 8192)) continue;
                NSNumber *index = @(operations.count);
                dispatch_group_enter(pending);
                NSBlockOperation *operation = [NSBlockOperation blockOperationWithBlock:^{
                    if (kind == 2 || kind == 3) {
                        NSError *error = nil;
                        NSArray *graph = GustLoadModuleGraphWithError(page.url, entry[2], kind == 3,
                            [entry[0] unsignedIntegerValue], &error);
                        if (graph) @synchronized (sources) { sources[index] = @[entry[0], @2, graph]; }
                        else if (self.timing && error) {
                            fprintf(stderr, "GUST_MODULE slot=%lu error=%ld %s\n",
                                    [entry[0] unsignedLongValue], (long)error.code,
                                    error.localizedDescription.UTF8String);
                        }
                        return;
                    }
                    GustResourceResponse *response = [[GustResourceResponse alloc] init];
                    gust_rust_fetch_resource(page.url.UTF8String, src.bytes, src.length,
                                              kind == 1, cors, (__bridge void *)response);
                    if (response.source) {
                        NSArray *resource = kind == 0 && response.url
                            ? @[entry[0], @(kind), response.source, response.url]
                            : @[entry[0], @(kind), response.source];
                        NSUInteger length = [response.source lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
                        @synchronized (sources) {
                            if (length <= maxResourceBytesPerPage - fetchedBytes) {
                                fetchedBytes += length;
                                sources[index] = resource;
                            } else if (self.timing) {
                                fprintf(stderr, "GUST_RESOURCE slot=%lu dropped: page resource budget exceeded\n",
                                        [entry[0] unsignedLongValue]);
                            }
                        }
                    } else if (self.timing && response.error) {
                        fprintf(stderr, "GUST_RESOURCE slot=%lu error=%s\n", [entry[0] unsignedLongValue],
                                response.error.UTF8String);
                    }
                }];
                operation.completionBlock = ^{ dispatch_group_leave(pending); };
                [operations addObject:operation];
            }
            tab.resourceRequests = operations;
            [ResourceQueue() addOperations:operations waitUntilFinished:NO];
            dispatch_group_notify(pending, dispatch_get_main_queue(), ^{
                if (tab.navigation != navigation || ![self.tabs containsObject:tab]) return;
                tab.resourceRequests = nil;
                NSMutableArray<NSArray *> *resources = [NSMutableArray array];
                for (NSNumber *index in [sources.allKeys sortedArrayUsingSelector:@selector(compare:)]) {
                    [resources addObject:sources[index]];
                }
                page.externalResources = resources;
                page.resourceFetchNS = nowNS() - started;
                [self showPage:page tab:tab navigation:navigation];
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
        self.status.hidden = NO;
        return;
    }

    GustTab *tab = self.activeTab;
    NSXPCConnection *connection = [self rendererForTab:tab];
    uint64_t renderingNavigation = self.navigation;
    CGFloat requestedScroll = self.scrollY;
    BOOL scrolling = self.scrollPending;
    self.scrollPending = NO;
    self.renderingTicket = ticket;

    uint64_t renderStart = nowNS();
    GustRenderReply reply = ^(NSData *data, NSArray *links, NSArray *times, NSString *title, NSString *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.renderingTicket == ticket) self.renderingTicket = 0;
            NSArray *interactiveLinks = [self consumePageCommands:links tab:tab
                navigation:renderingNavigation connection:connection];
            if (self.renderTicket != ticket) {
                return;
            }
            if (data.length != (size_t)width * height * 4) {
                self.status.stringValue = error ?: @"The renderer returned an invalid frame.";
                self.status.hidden = NO;
                return;
            }
            CGFloat frameScroll = requestedScroll;
            if (times.count >= 8) {
                frameScroll = [times[6] doubleValue];
                self.contentHeight = [times[7] doubleValue];
                CGFloat maximum = fmax(0, self.contentHeight - self.canvas.bounds.size.height);
                self.scrollY = self.scrollPending ? fmin(maximum, self.scrollY) : frameScroll;
                self.scrollPending = self.scrollY != frameScroll;
            }
            tab.retriedRenderer = NO;
            self.canvas.links = interactiveLinks;
            [self updateInlineVideo];
            [self positionFormEditor];
            self.activeTab.title = title.length ? title : (self.activeTab.url.length ? self.activeTab.url : @"New Tab");
            [self updateChrome];
            self.window.title = title.length ? [title stringByAppendingString:@" — Gust"] : @"Gust";
            NSString *url = self.page.url ?: self.address.stringValue;
            self.status.stringValue = [NSString stringWithFormat:@"HTTP %u  ·  %@",
                                       self.page.status, url];
            self.status.hidden = YES;
            if (self.timing && times.count >= 8) {
                fprintf(stderr, "GUST_TIMING {\"headers_ns\":%llu,\"fetch_ns\":%llu,"
                        "\"resource_fetch_ns\":%llu,\"parse_ns\":%llu,\"script_ns\":%llu,"
                        "\"style_ns\":%llu,\"layout_ns\":%llu,"
                        "\"raster_ns\":%llu,\"render_ns\":%llu,\"renderer_roundtrip_ns\":%llu}\n",
                        self.page.headersNS, self.page.fetchNS, self.page.resourceFetchNS,
                        [times[0] unsignedLongLongValue],
                        [times[1] unsignedLongLongValue], [times[2] unsignedLongLongValue],
                        [times[3] unsignedLongLongValue], [times[4] unsignedLongLongValue],
                        [times[5] unsignedLongLongValue], nowNS() - renderStart);
            }
            self.paintedClickStart = self.pendingClickStart;
            self.pendingClickStart = 0;
            self.scrollFrameReady = scrolling;
            self.scrollFrameOffset = frameScroll;
            if (scrolling) {
                [self presentOnCPU:data width:width height:height scale:scale];
            } else {
                [self presentFrame:data width:width height:height scale:scale ticket:ticket];
            }
            [self scheduleScrollRender];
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
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.renderingTicket == ticket) self.renderingTicket = 0;
            if (self.renderTicket != ticket) return;
            [self discardRenderer:connection tab:tab];
            if (tab.retriedRenderer) {
                self.status.stringValue = error.localizedDescription;
                self.status.hidden = NO;
            } else {
                tab.retriedRenderer = YES;
                [self render:++self.renderTicket];
            }
        });
    }];
    [remote renderHTML:self.page.body documentID:self.navigation
        documentURL:self.page.url csp:self.page.csp cookies:GustDocumentCookies(self.page.url)
        scriptsAllowed:!self.page.restrictsScripts
        stylesAllowed:!self.page.restrictsStyles resources:self.page.externalResources ?: @[]
                 width:width height:height scale:scale
                 scrollY:requestedScroll reply:reply];
}

- (void)presentFrame:(NSData *)data width:(uint32_t)width height:(uint32_t)height
                scale:(double)scale ticket:(uint64_t)ticket {
    if (self.prefersMetal && !self.metal) {
        self.metal = [[GustMetalPresenter alloc] init];
        if (self.metal) {
            self.canvas.wantsLayer = YES;
            self.metal.layer.frame = self.canvas.bounds;
            [self.canvas.layer insertSublayer:self.metal.layer atIndex:0];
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
                    browser.metalEverPresented = YES;
                    browser.metalFailures = 0;
                    [browser didPresentOnMetal:displayTime queued:queued];
                } else {
                    [browser presentOnCPU:data width:width height:height scale:scale];
                    BOOL visible = browser.window.occlusionState & NSWindowOcclusionStateVisible;
                    if (!browser.metalEverPresented && visible && ++browser.metalFailures >= 1) {
                        [CATransaction begin];
                        [CATransaction setDisableActions:YES];
                        [browser.metal.layer removeFromSuperlayer];
                        [CATransaction commit];
                        browser.metal = nil;
                        browser.prefersMetal = NO;
                    }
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
    CGImageRef image = cgImageFromPixels(data, width, height);
    if (!image) {
        [self.canvas setFrameImage:NULL scale:scale];
        self.status.stringValue = @"The renderer returned an invalid frame.";
        return;
    }
    [self.canvas setFrameImage:image scale:scale];
    CGImageRelease(image);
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
    if (self.scrollFrameReady) {
        self.scrollFrameReady = NO;
        if (self.timing) {
            fprintf(stderr, "GUST_TIMING {\"scroll_offset_css_px\":%.3f,\"scroll_draw_ns\":%llu}\n",
                    self.scrollFrameOffset, drawn);
        }
    }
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
        NSDictionary<NSString *, NSString *> *environment = NSProcessInfo.processInfo.environment;
        browser.timing = [environment[@"GUST_TIMING"] isEqualToString:@"1"];
        browser.snapshotPath = environment[@"GUST_SNAPSHOT_PATH"];
#if GUST_TEST_HOOKS
        // TEST ONLY: trust one extra DER root for loopback hosts, so a script can drive the real window
        // against a local HTTPS fixture. Without the variable nothing changes. While it is set the
        // window can only load loopback addresses (net.m enforces this). Release builds are compiled
        // without this block and ignore the variable.
        NSString *fixtureRootPath = environment[@"GUST_TEST_FIXTURE_ROOT"];
        NSData *fixtureRoot = fixtureRootPath.isAbsolutePath ? [NSData dataWithContentsOfFile:fixtureRootPath] : nil;
        if (fixtureRoot.length) {
            gust_set_test_fixture_root(fixtureRoot.bytes, fixtureRoot.length);
            [GustDownloadManager sharedManager].fixtureRootCertificate = fixtureRoot;
        }
#endif
        // Core Animation presents the renderer's CPU frame directly (see GustCanvas). The Metal blit path
        // adds a ~110 MiB transient, shows no latency benefit (scroll frames use the CPU path), and its
        // drawables were never presented in the sessions measured, so it is opt-in: GUST_RENDERER=metal.
        browser.prefersMetal = !browser.snapshotPath.length &&
            [environment[@"GUST_RENDERER"] isEqualToString:@"metal"];
        if ([browser.initialURL.lowercaseString hasPrefix:@"https://"]) {
            // The fixture trust above is already in place. Claims are normally enabled by
            // connectDownloads; do it first so an attachment is handed to the downloads manager
            // exactly as it would be by a load that starts after launch.
            GustDownloadsEnableNavigationClaims();
            browser.earlyLoad = [GustEarlyLoad startWithURL:browser.initialURL];
        }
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

static NSNumber *formProbeNode(NSArray *links, NSPoint point) {
    NSNumber *node = nil;
    for (NSArray *entry in links) {
        if (entry.count != 5 || ![entry[4] isKindOfClass:NSNumber.class]) continue;
        NSRect rect = NSMakeRect([entry[0] doubleValue], [entry[1] doubleValue],
                                 [entry[2] doubleValue], [entry[3] doubleValue]);
        if (NSPointInRect(point, rect)) node = entry[4];
    }
    return node;
}

static BOOL verifyRendererForm(id<GustRenderer> remote) {
    dispatch_semaphore_t completed = dispatch_semaphore_create(0);
    NSData *fixture = [@"<!doctype html><form method='post' action='/login'>"
                       "<input name='secret' type='password' value='sample' "
                       "style='position:absolute;left:10px;top:10px;width:120px;height:20px'>"
                       "<button name='mode' value='login' "
                       "style='position:absolute;left:10px;top:40px;width:120px;height:20px'>Login</button>"
                       "<button id='cancelled' "
                       "style='position:absolute;left:10px;top:70px;width:120px;height:20px'>Cancel</button>"
                       "</form><script>document.getElementById('cancelled').addEventListener('click',"
                       "event => event.preventDefault());</script>" dataUsingEncoding:NSUTF8StringEncoding];
    __block NSNumber *passwordNode;
    __block NSNumber *submitNode;
    __block NSNumber *cancelledNode;
    [remote renderHTML:fixture documentID:3 documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES resources:@[]
        width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
        (void)timing;
        (void)title;
        if (!error && data.length == 200 * 100 * 4) {
            passwordNode = formProbeNode(links, NSMakePoint(20, 20));
            submitNode = formProbeNode(links, NSMakePoint(20, 50));
            cancelledNode = formProbeNode(links, NSMakePoint(20, 80));
        }
        dispatch_semaphore_signal(completed);
    }];
    if (!awaitSignal(completed, 10) || !passwordNode || !submitNode || !cancelledNode) return NO;

    __block BOOL focused = NO;
    [remote clickDocument:3 node:passwordNode.unsignedLongLongValue trusted:YES
        reply:^(BOOL prevented, NSString *value, BOOL password, NSArray *submission) {
        focused = !prevented && [value isEqualToString:@"sample"] && password && !submission;
        dispatch_semaphore_signal(completed);
    }];
    if (!awaitSignal(completed, 10) || !focused) return NO;

    NSArray *expected = @[@"/login", @YES, @[@"secret", @"dummy +é"], @[@"mode", @"login"]];
    __block BOOL edited = NO;
    [remote endFormInput:3 node:passwordNode.unsignedLongLongValue value:@"dummy +é" submit:YES
        reply:^(NSArray *submission) {
        edited = [submission isEqualToArray:expected];
        dispatch_semaphore_signal(completed);
    }];
    if (!awaitSignal(completed, 10) || !edited) return NO;

    __block BOOL submitted = NO;
    [remote clickDocument:3 node:submitNode.unsignedLongLongValue trusted:YES
        reply:^(BOOL prevented, NSString *value, BOOL password, NSArray *submission) {
        submitted = !prevented && !value && !password && [submission isEqualToArray:expected];
        dispatch_semaphore_signal(completed);
    }];
    if (!awaitSignal(completed, 10) || !submitted) return NO;

    __block BOOL cancelled = NO;
    [remote clickDocument:3 node:cancelledNode.unsignedLongLongValue trusted:YES
        reply:^(BOOL prevented, NSString *value, BOOL password, NSArray *submission) {
        cancelled = prevented && !value && !password && !submission;
        dispatch_semaphore_signal(completed);
    }];
    return awaitSignal(completed, 10) && cancelled;
}

#include "window/verify/web.inc"
#include "window/verify/page-socket.inc"
#include "window/verify/mse.inc"
#include "window/verify/live-import.inc"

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
        NSData *body = [@"<!doctype html><title>Before script</title><link rel='stylesheet' href='layout.css'>"
                         "<body><div id='box'></div>"
                         "<script>document.querySelector('title').textContent = 'Scripted recovery';</script>"
                       dataUsingEncoding:NSUTF8StringEncoding];
        [next prepareHTML:body documentID:1 documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES
            reply:^(NSArray *requests, NSString *error) {
            NSArray *entry = requests.firstObject;
            if (error || requests.count != 1 || !IsResourceEntry(entry) ||
                ![entry[1] boolValue] || ![entry[2] isEqual:@"layout.css"]) {
                dispatch_semaphore_signal(rendered);
                return;
            }
            NSString *css = @"body { margin:0 } #box { width:100px; height:80px; background:#19324b }";
            [next renderHTML:body documentID:1 documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES resources:@[@[entry[0], entry[1], css]]
                width:200 height:100 scale:1 scrollY:0
                reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *renderError) {
                    (void)links;
                    (void)timing;
                    const uint8_t *pixel = data.length == 200 * 100 * 4 ?
                        (const uint8_t *)data.bytes + (10 * 200 + 10) * 4 : NULL;
                    producedFrame = !renderError && pixel && pixel[0] == 0x4b && pixel[1] == 0x32 &&
                        pixel[2] == 0x19 && [title isEqualToString:@"Scripted recovery"];
                    dispatch_semaphore_signal(rendered);
                }];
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
            [next renderHTML:timerBody documentID:2 documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:NO resources:@[] width:200 height:100 scale:1 scrollY:0
                reply:^(NSData *initial, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
                    (void)links;
                    if (error || initial.length != 200 * 100 * 4 || timing.count < 9 ||
                        ![title isEqualToString:@"Before timer"] || [timing[8] longLongValue] < 0) {
                        dispatch_semaphore_signal(timerDone);
                        return;
                    }
                    int64_t delay = [timing[8] longLongValue];
                    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, delay * NSEC_PER_MSEC), dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
                        [next renderHTML:timerBody documentID:2 documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:NO resources:@[] width:200 height:100 scale:1 scrollY:0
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
        BOOL formVerified = recovered && verifyRendererForm(next);
        BOOL webVerified = recovered && verifyWebPlatform(next);
        BOOL importsVerified = recovered && verifyRendererDynamicImports(next);
        BOOL insertedVerified = recovered && verifyRendererInsertedScripts(next);
        [connection invalidate];
        fprintf(stderr, "Renderer recovery and linked stylesheet frame %s.\n",
                recovered ? "verified" : "failed");
        fprintf(stderr, "Renderer delayed timer frame %s.\n", timerVerified ? "verified" : "failed");
        fprintf(stderr, "Renderer form interaction %s.\n", formVerified ? "verified" : "failed");
        fprintf(stderr, "Renderer modules, WebSocket events, and inline video %s.\n",
                webVerified ? "verified" : "failed");
        fprintf(stderr, "Renderer dynamic module imports %s.\n",
                importsVerified ? "verified" : "failed");
        fprintf(stderr, "Renderer inserted scripts %s.\n", insertedVerified ? "verified" : "failed");
        return recovered && timerVerified && formVerified && webVerified && importsVerified &&
            insertedVerified ? 0 : 1;
    }
}
