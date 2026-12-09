#import "modules.h"

#include <stdbool.h>
#include <stdint.h>

extern void gust_rust_fetch_module(const char *documentURL, const char *url, void *context);
extern bool gust_rust_module_dependencies(const uint8_t *source, size_t len, void *context);

static const NSUInteger MaxModuleBytes = 1024 * 1024;
// The Rust parser accepts at most this many bytes per source.
static const NSUInteger MaxModuleSourceBytes = 256 * 1024;
static const NSUInteger MaxModuleDepth = 12;
static const NSUInteger MaxModuleRequests = 32;
static const NSUInteger MaxModuleEdges = 256;
static const NSUInteger MaxModuleURLBytes = 8192;

NSErrorDomain const GustModuleErrorDomain = @"GustModuleErrorDomain";
NSString *const GustModuleErrorOriginKey = @"GustModuleErrorOrigin";
NSString *const GustModuleErrorRequestIndexKey = @"GustModuleErrorRequestIndex";

@interface GustModuleResponse : NSObject
@property(copy) NSString *url;
@property(copy) NSString *source;
@property(copy) NSString *error;
@property GustModuleError failure;
@property NSUInteger sourceBytes;
@property NSMutableArray<NSString *> *dependencies;
@end

@implementation GustModuleResponse
@end

// One module request that started before the depth-first walk reached it.
@interface GustModuleFetch : NSObject
@property(strong) dispatch_semaphore_t done;
@property(strong) GustModuleResponse *response;
@end

@implementation GustModuleFetch
@end

void gust_set_module_response(void *context, const uint8_t *url, size_t urlLen,
                              const uint8_t *source, size_t sourceLen) {
    GustModuleResponse *response = (__bridge GustModuleResponse *)context;
    if (urlLen > MaxModuleURLBytes || sourceLen > MaxModuleBytes) {
        response.failure = GustModuleErrorSizeLimit;
        return;
    }
    response.url = [[NSString alloc] initWithBytes:url length:urlLen encoding:NSUTF8StringEncoding];
    response.source = [[NSString alloc] initWithBytes:source length:sourceLen encoding:NSUTF8StringEncoding];
    response.sourceBytes = sourceLen;
}

void gust_add_module_dependency(void *context, const uint8_t *specifier, size_t len) {
    GustModuleResponse *response = (__bridge GustModuleResponse *)context;
    if (response.failure != 0) {
        return;
    }
    if (len > MaxModuleURLBytes || response.dependencies.count >= MaxModuleEdges) {
        response.failure = GustModuleErrorGraphLimit;
        return;
    }
    NSString *value = [[NSString alloc] initWithBytes:specifier length:len encoding:NSUTF8StringEncoding];
    if (value == nil) {
        response.failure = GustModuleErrorParse;
        return;
    }
    [response.dependencies addObject:value];
}

static NSURLComponents *CanonicalHTTPSURL(NSString *input, NSURL *base, BOOL requireURLLike) {
    NSString *text = [input stringByTrimmingCharactersInSet:
        [NSCharacterSet characterSetWithCharactersInString:@" \t\n\r\f"]];
    if (text.length == 0 || [text lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > MaxModuleURLBytes ||
        [text rangeOfCharacterFromSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].location != NSNotFound ||
        [text rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound ||
        [text containsString:@"\\"]) {
        return nil;
    }
    if (requireURLLike && ![text.lowercaseString hasPrefix:@"https://"] &&
        ![text hasPrefix:@"/"] && ![text hasPrefix:@"./"] && ![text hasPrefix:@"../"]) {
        return nil;
    }
    NSURL *url = [[NSURL URLWithString:text relativeToURL:base] absoluteURL];
    if (url == nil) {
        return nil;
    }
    NSURLComponents *parts = [NSURLComponents componentsWithURL:url.standardizedURL
                                         resolvingAgainstBaseURL:YES];
    if (![parts.scheme.lowercaseString isEqualToString:@"https"] || parts.host.length == 0 ||
        parts.user != nil || parts.password != nil ||
        (parts.port != nil && (parts.port.integerValue < 1 || parts.port.integerValue > UINT16_MAX))) {
        return nil;
    }
    parts.scheme = @"https";
    parts.percentEncodedHost = parts.percentEncodedHost.lowercaseString;
    parts.fragment = nil;
    if ([parts.port isEqualToNumber:@443]) {
        parts.port = nil;
    }
    if (parts.path.length == 0) {
        parts.path = @"/";
    }
    return parts.URL == nil ? nil : parts;
}

static BOOL SameOrigin(NSURLComponents *first, NSURLComponents *second) {
    return first != nil && second != nil &&
        [first.percentEncodedHost isEqualToString:second.percentEncodedHost] &&
        [(first.port ?: @443) isEqualToNumber:(second.port ?: @443)];
}

static NSString *ModuleErrorDescription(GustModuleError code) {
    switch (code) {
        case GustModuleErrorInvalidURL: return @"Unsupported or invalid module URL";
        case GustModuleErrorOriginPolicy: return @"Module must stay on the document’s HTTPS origin";
        case GustModuleErrorTransfer: return @"Module HTTPS request failed";
        case GustModuleErrorResponse: return @"Invalid module response";
        case GustModuleErrorSizeLimit: return @"Module source size limit exceeded";
        case GustModuleErrorGraphLimit: return @"Module dependency graph limit exceeded";
        case GustModuleErrorParse: return @"Module syntax is invalid or unsupported";
    }
}

static NSError *ModuleError(GustModuleError code, NSURLComponents *url, NSUInteger requestIndex) {
    NSMutableDictionary<NSString *, id> *details = [@{
        NSLocalizedDescriptionKey: ModuleErrorDescription(code),
        GustModuleErrorRequestIndexKey: @(requestIndex)
    } mutableCopy];
    if (url != nil) {
        NSURLComponents *origin = [NSURLComponents new];
        origin.scheme = @"https";
        origin.percentEncodedHost = url.percentEncodedHost;
        origin.port = url.port;
        if (origin.string != nil) {
            details[GustModuleErrorOriginKey] = origin.string;
        }
    }
    return [NSError errorWithDomain:GustModuleErrorDomain code:code userInfo:details];
}

@interface GustModuleGraph : NSObject
@property NSURLComponents *document;
@property NSMutableDictionary<NSString *, NSString *> *aliases;
@property NSMutableDictionary<NSString *, NSArray *> *records;
@property NSMutableArray<NSArray *> *orderedRecords;
@property NSUInteger bytes;
@property NSUInteger edges;
@property NSUInteger requests;
// Speculative loading. The depth-first walk below stays the authority: it visits modules in the
// same order, counts the same requests and reports the same errors and limits as a sequential
// load. Meanwhile each arriving module's validated same-origin imports are requested at once, so
// the waiting overlaps instead of adding up. Speculation stops at the depth limit, never leaves
// the document's origin, and starts at most MaxModuleRequests requests in all. Anything it
// fetches that the walk never needs is dropped.
@property(strong) NSLock *lock;
@property NSMutableDictionary<NSString *, GustModuleFetch *> *prefetched;
@property NSMutableSet<NSString *> *requested;
@property NSUInteger networkRequests;
@property NSError *error;
@property(copy) BOOL (^isCancelled)(void);
- (NSString *)loadURL:(NSURLComponents *)target depth:(NSUInteger)depth;
- (BOOL)loadSource:(NSString *)source key:(NSString *)key url:(NSURLComponents *)url
             depth:(NSUInteger)depth requestIndex:(NSUInteger)requestIndex;
@end

@implementation GustModuleGraph
- (NSString *)loadURL:(NSURLComponents *)target depth:(NSUInteger)depth {
    if (self.isCancelled && self.isCancelled()) return nil;
    if (!SameOrigin(target, self.document)) {
        self.error = ModuleError(GustModuleErrorOriginPolicy, target, self.requests + 1);
        return nil;
    }
    NSString *requestKey = target.string;
    NSString *knownKey = self.aliases[requestKey];
    if (knownKey != nil) {
        return knownKey;
    }
    if (depth > MaxModuleDepth || self.requests >= MaxModuleRequests) {
        self.error = ModuleError(GustModuleErrorGraphLimit, target, self.requests + 1);
        return nil;
    }
    self.requests++;
    GustModuleResponse *response;
    GustModuleFetch *started;
    [self.lock lock];
    started = self.prefetched[requestKey];
    [self.prefetched removeObjectForKey:requestKey];
    if (started == nil) {
        [self.requested addObject:requestKey];
        self.networkRequests++;
    }
    [self.lock unlock];
    if (started != nil) {
        while (dispatch_semaphore_wait(started.done, dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC)) != 0) {
            if (self.isCancelled && self.isCancelled()) return nil;
        }
        response = started.response;
    } else {
        response = [GustModuleResponse new];
        gust_rust_fetch_module(self.document.string.UTF8String, requestKey.UTF8String, (__bridge void *)response);
    }
    if (self.isCancelled && self.isCancelled()) return nil;
    if (response.failure != 0) {
        self.error = ModuleError(response.failure, target, self.requests);
        return nil;
    }
    if (response.error != nil) {
        self.error = ModuleError(GustModuleErrorTransfer, target, self.requests);
        return nil;
    }
    if (response.url == nil || response.source == nil) {
        self.error = ModuleError(GustModuleErrorResponse, target, self.requests);
        return nil;
    }
    if (response.sourceBytes > MaxModuleBytes - self.bytes) {
        self.error = ModuleError(GustModuleErrorSizeLimit, target, self.requests);
        return nil;
    }
    self.bytes += response.sourceBytes;
    NSURLComponents *resolved = CanonicalHTTPSURL(response.url, nil, YES);
    if (resolved == nil) {
        self.error = ModuleError(GustModuleErrorResponse, target, self.requests);
        return nil;
    }
    if (!SameOrigin(resolved, self.document)) {
        self.error = ModuleError(GustModuleErrorOriginPolicy, resolved, self.requests);
        return nil;
    }
    NSString *key = resolved.string;
    self.aliases[requestKey] = key;
    self.aliases[key] = key;
    if (self.records[key] == nil &&
        ![self loadSource:response.source key:key url:resolved depth:depth requestIndex:self.requests]) {
        return nil;
    }
    return key;
}

// Starts requests for validated same-origin imports of a module at `depth`. Runs on the walk's
// thread and on the speculative workers.
- (void)prefetchTargets:(NSArray<NSURLComponents *> *)targets depth:(NSUInteger)depth {
    if (depth + 1 > MaxModuleDepth || (self.isCancelled && self.isCancelled())) return;
    NSString *document = self.document.string;
    for (NSURLComponents *target in targets) {
        NSString *requestKey = target.string;
        GustModuleFetch *fetch = [GustModuleFetch new];
        fetch.done = dispatch_semaphore_create(0);
        fetch.response = [GustModuleResponse new];
        [self.lock lock];
        BOOL start = ![self.requested containsObject:requestKey] && self.networkRequests < MaxModuleRequests;
        if (start) {
            [self.requested addObject:requestKey];
            self.prefetched[requestKey] = fetch;
            self.networkRequests++;
        }
        [self.lock unlock];
        if (!start) continue;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            gust_rust_fetch_module(document.UTF8String, requestKey.UTF8String, (__bridge void *)fetch.response);
            dispatch_semaphore_signal(fetch.done);
            [self speculateImportsOf:fetch.response depth:depth + 1];
        });
    }
}

// Reads the imports of a module that just arrived and requests them. Every check the walk makes
// is made here too; on any doubt this simply stops, and the walk reports the error itself.
- (void)speculateImportsOf:(GustModuleResponse *)response depth:(NSUInteger)depth {
    if (response.failure != 0 || response.error != nil || response.url == nil || response.source == nil ||
        depth + 1 > MaxModuleDepth) {
        return;
    }
    NSURLComponents *resolved = CanonicalHTTPSURL(response.url, nil, YES);
    NSData *data = [response.source dataUsingEncoding:NSUTF8StringEncoding];
    if (resolved == nil || !SameOrigin(resolved, self.document) || data == nil ||
        data.length > MaxModuleSourceBytes) {
        return;
    }
    GustModuleResponse *parsed = [GustModuleResponse new];
    parsed.dependencies = [NSMutableArray array];
    const uint8_t *bytes = data.length == 0 ? (const uint8_t *)"" : data.bytes;
    if (!gust_rust_module_dependencies(bytes, data.length, (__bridge void *)parsed) || parsed.failure != 0 ||
        parsed.dependencies.count > MaxModuleEdges) {
        return;
    }
    NSMutableArray<NSURLComponents *> *targets = [NSMutableArray arrayWithCapacity:parsed.dependencies.count];
    for (NSString *specifier in parsed.dependencies) {
        NSURLComponents *target = CanonicalHTTPSURL(specifier, resolved.URL, YES);
        if (target == nil || !SameOrigin(target, self.document)) return;
        [targets addObject:target];
    }
    [self prefetchTargets:targets depth:depth];
}

- (BOOL)loadSource:(NSString *)source key:(NSString *)key url:(NSURLComponents *)url
             depth:(NSUInteger)depth requestIndex:(NSUInteger)requestIndex {
    NSData *sourceData = [source dataUsingEncoding:NSUTF8StringEncoding];
    if (sourceData == nil) {
        self.error = ModuleError(GustModuleErrorResponse, url, requestIndex);
        return NO;
    }
    if (sourceData.length > MaxModuleSourceBytes) {
        self.error = ModuleError(GustModuleErrorSizeLimit, url, requestIndex);
        return NO;
    }
    GustModuleResponse *result = [GustModuleResponse new];
    result.dependencies = [NSMutableArray array];
    const uint8_t *bytes = sourceData.length == 0 ? (const uint8_t *)"" : sourceData.bytes;
    BOOL parsed = gust_rust_module_dependencies(bytes, sourceData.length, (__bridge void *)result);
    if (!parsed || result.failure != 0) {
        self.error = ModuleError(result.failure ?: GustModuleErrorParse, url, requestIndex);
        return NO;
    }
    if (result.dependencies.count > MaxModuleEdges - self.edges) {
        self.error = ModuleError(GustModuleErrorGraphLimit, url, requestIndex);
        return NO;
    }
    self.edges += result.dependencies.count;

    // Validate direct imports before issuing any of their requests. This avoids
    // fetching a valid sibling when this module already has a disallowed edge.
    NSURL *base = url.URL;
    NSMutableArray<NSURLComponents *> *targets = [NSMutableArray arrayWithCapacity:result.dependencies.count];
    for (NSString *specifier in result.dependencies) {
        NSURLComponents *target = CanonicalHTTPSURL(specifier, base, YES);
        if (target == nil) {
            self.error = ModuleError(GustModuleErrorInvalidURL, url, requestIndex);
            return NO;
        }
        if (!SameOrigin(target, self.document)) {
            self.error = ModuleError(GustModuleErrorOriginPolicy, target, requestIndex);
            return NO;
        }
        [targets addObject:target];
    }

    NSMutableArray<NSArray *> *edges = [NSMutableArray arrayWithCapacity:result.dependencies.count];
    NSArray *record = @[key, source, edges];
    // Reserve the record before traversing edges so a cycle reuses the same module.
    self.records[key] = record;
    [self.orderedRecords addObject:record];
    [self prefetchTargets:targets depth:depth];
    for (NSUInteger index = 0; index < targets.count; index++) {
        NSString *resolved = [self loadURL:targets[index] depth:depth + 1];
        if (resolved == nil) {
            return NO;
        }
        [edges addObject:@[result.dependencies[index], resolved]];
    }
    return YES;
}
@end

static NSArray *LoadModuleGraph(NSString *documentURL, NSString *input, BOOL inlineModule,
                                NSUInteger slot, NSString *referrer, BOOL (^isCancelled)(void),
                                NSError **error) {
    if (error != NULL) {
        *error = nil;
    }
    NSURLComponents *document = CanonicalHTTPSURL(documentURL, nil, YES);
    if (document == nil) {
        if (error != NULL) *error = ModuleError(GustModuleErrorInvalidURL, nil, inlineModule ? 0 : 1);
        return nil;
    }
    GustModuleGraph *graph = [GustModuleGraph new];
    graph.document = document;
    graph.isCancelled = isCancelled;
    graph.aliases = [NSMutableDictionary dictionary];
    graph.records = [NSMutableDictionary dictionary];
    graph.orderedRecords = [NSMutableArray array];
    graph.lock = [NSLock new];
    graph.prefetched = [NSMutableDictionary dictionary];
    graph.requested = [NSMutableSet set];
    NSString *key;
    if (inlineModule) {
        key = [NSString stringWithFormat:@"inline-module:%lu:%@", (unsigned long)slot, documentURL];
        graph.bytes = [input lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
        if (graph.bytes > MaxModuleBytes) {
            graph.error = ModuleError(GustModuleErrorSizeLimit, document, 0);
        } else if (![graph loadSource:input key:key url:document depth:0 requestIndex:0]) {
            key = nil;
        }
    } else {
        // HTML src attributes allow document-relative paths without a leading "./".
        NSURLComponents *base = document;
        if (referrer.length && ![referrer hasPrefix:@"inline-module:"]) {
            base = CanonicalHTTPSURL(referrer, nil, YES);
            if (!SameOrigin(base, document)) {
                if (error != NULL) *error = ModuleError(GustModuleErrorOriginPolicy, base, 1);
                return nil;
            }
        }
        NSURLComponents *target = CanonicalHTTPSURL(input, base.URL, referrer != nil);
        if (target == nil) {
            graph.error = ModuleError(GustModuleErrorInvalidURL, document, 1);
        } else {
            key = [graph loadURL:target depth:0];
        }
    }
    if (graph.error != nil) {
        if (error != NULL) *error = graph.error;
        return nil;
    }
    return key ? @[key, graph.orderedRecords] : nil;
}

NSArray *GustLoadModuleGraph(NSString *documentURL, NSString *input, BOOL inlineModule, NSUInteger slot) {
    return GustLoadModuleGraphWithError(documentURL, input, inlineModule, slot, NULL);
}

NSArray *GustLoadModuleGraphWithError(NSString *documentURL, NSString *input, BOOL inlineModule,
                                     NSUInteger slot, NSError **error) {
    return LoadModuleGraph(documentURL, input, inlineModule, slot, nil, nil, error);
}

NSArray *GustLoadDynamicModuleGraph(NSString *documentURL, NSString *referrer, NSString *specifier,
                                    BOOL (^isCancelled)(void), NSError **error) {
    return LoadModuleGraph(documentURL, specifier, NO, 0, referrer, isCancelled, error);
}
