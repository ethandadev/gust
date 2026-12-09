#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <Security/SecProtocolTypes.h>
#import <dispatch/dispatch.h>
#include <stdint.h>
#include <time.h>

typedef struct {
    const uint8_t *data;
    size_t len;
} RustwebBytes;

// Keep this layout identical to NativeResponse in src/net.rs.
typedef struct {
    const void *owner;
    RustwebBytes url;
    RustwebBytes content_type;
    RustwebBytes body;
    RustwebBytes error;
    RustwebBytes protocol;
    uint64_t headers_elapsed_nanos;
    uint16_t status;
    uint8_t has_headers_elapsed;
    uint8_t restricts_scripts;
    uint8_t error_kind;
    uint8_t cache_state;
} RustwebFetchResponse;

// Keep these values identical to ErrorKind::from_native in src/net.rs.
enum {
    RustwebErrorOther = 0,
    RustwebErrorInvalidURL = 1,
    RustwebErrorInsecureScheme = 2,
    RustwebErrorCertificate = 3,
    RustwebErrorTLS = 4,
    RustwebErrorDNS = 5,
    RustwebErrorConnection = 6,
    RustwebErrorOffline = 7,
    RustwebErrorTimeout = 8,
    RustwebErrorTooManyRedirects = 9,
    RustwebErrorRedirectBlocked = 10,
    RustwebErrorTooLarge = 11,
    RustwebErrorBadResponse = 12,
    RustwebErrorBlocked = 13,
    RustwebErrorCancelled = 14,
};

// Keep these values identical to CacheState in src/net.rs.
enum {
    RustwebCacheNetwork = 0,
    RustwebCacheFresh = 1,
    RustwebCacheRevalidated = 2,
};

static const NSUInteger maxBodyBytes = 32 * 1024 * 1024;
static const NSUInteger maxScriptBodyBytes = 256 * 1024;
static const NSUInteger maxURLBytes = 32 * 1024;
static const NSUInteger maxRedirects = 10;
static const NSTimeInterval idleTimeout = 10;
static const NSTimeInterval pageResourceTimeout = 30;
// External scripts are small, and a page may request several in a row.
static const NSTimeInterval scriptResourceTimeout = 10;
// Fixture requests exist only in tests, which exercise the timeouts on purpose.
static const NSTimeInterval fixtureIdleTimeout = 3;
static const NSTimeInterval fixtureResourceTimeout = 6;

static BOOL IsValidPort(NSNumber *port) {
    return port == nil || (port.integerValue >= 1 && port.integerValue <= UINT16_MAX);
}

// A host that NSURL decoded from percent escapes could differ from the text a check saw.
// Real sites never escape ASCII in a host name, and IDN hosts escape only non-ASCII bytes.
static BOOL HasPlainHost(NSURL *url) {
    NSURLComponents *components = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:YES];
    NSString *encoded = components.percentEncodedHost;
    if (encoded.length == 0) {
        return NO;
    }
    for (NSUInteger index = 0; index < encoded.length; index++) {
        if ([encoded characterAtIndex:index] != '%') {
            continue;
        }
        if (index + 2 >= encoded.length) {
            return NO;
        }
        NSScanner *scanner = [NSScanner scannerWithString:[encoded substringWithRange:NSMakeRange(index + 1, 2)]];
        unsigned int value = 0;
        if (![scanner scanHexInt:&value] || value < 0x80) {
            return NO;
        }
        index += 2;
    }
    return YES;
}

static BOOL IsHTTPSURL(NSURL *url) {
    return url.scheme.length != 0 &&
           [url.scheme caseInsensitiveCompare:@"https"] == NSOrderedSame &&
           url.host.length != 0 && url.user == nil && url.password == nil &&
           IsValidPort(url.port) && url.absoluteString.length <= maxURLBytes && HasPlainHost(url);
}

static BOOL SharesHTTPSOrigin(NSURL *url, NSURL *origin) {
    if (!IsHTTPSURL(url) || !IsHTTPSURL(origin)) {
        return NO;
    }

    NSNumber *port = url.port ?: @443;
    NSNumber *originPort = origin.port ?: @443;
    if (![port isEqualToNumber:originPort]) {
        return NO;
    }

    // NSURL.host is the decoded, IDNA-mapped (punycode) form that the connection uses, so
    // "münchen.de" and "xn--mnchen-3ya.de" are one origin. A trailing dot stays distinct.
    return [url.host caseInsensitiveCompare:origin.host] == NSOrderedSame;
}

static BOOL IsJavaScriptContentType(NSString *contentType) {
    if (contentType.length == 0) {
        return NO;
    }

    // A combined Content-Type field is ambiguous. Quoted parameter values can contain commas.
    BOOL quoted = NO;
    for (NSUInteger index = 0; index < contentType.length; index++) {
        unichar character = [contentType characterAtIndex:index];
        if (quoted && character == '\\') {
            index++;
        } else if (character == '"') {
            quoted = !quoted;
        } else if (!quoted && character == ',') {
            return NO;
        }
    }
    if (quoted) {
        return NO;
    }
    NSRange semicolon = [contentType rangeOfString:@";"];
    NSString *essence = semicolon.location == NSNotFound ? contentType : [contentType substringToIndex:semicolon.location];
    essence = [[essence stringByTrimmingCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@" \t"]] lowercaseString];
    // JavaScript MIME type essences, https://mimesniff.spec.whatwg.org/#javascript-mime-type
    return [@[
        @"application/ecmascript", @"application/javascript", @"application/x-ecmascript", @"application/x-javascript",
        @"text/ecmascript", @"text/javascript", @"text/javascript1.0", @"text/javascript1.1",
        @"text/javascript1.2", @"text/javascript1.3", @"text/javascript1.4", @"text/javascript1.5",
        @"text/jscript", @"text/livescript", @"text/x-ecmascript", @"text/x-javascript",
    ] containsObject:essence];
}

static NSURL *ParseURL(RustwebBytes bytes, NSURL *base) {
    if (bytes.len == 0 || bytes.len > maxURLBytes) {
        return nil;
    }
    NSString *input = [[NSString alloc] initWithBytes:bytes.data
                                              length:bytes.len
                                            encoding:NSUTF8StringEncoding];
    if (base != nil) {
        input = [input stringByTrimmingCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@" \t\n\r\f"]];
    }
    if (input.length == 0 ||
        [input rangeOfCharacterFromSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].location != NSNotFound ||
        [input rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound) {
        return nil;
    }
    return [NSURL URLWithString:input relativeToURL:base].absoluteURL;
}

static BOOL IsLoopbackHost(NSString *host) {
    NSString *name = host.lowercaseString;
    return [name isEqualToString:@"localhost"] ||
           [name isEqualToString:@"127.0.0.1"] ||
           [name isEqualToString:@"::1"] ||
           [name isEqualToString:@"[::1]"];
}

static uint8_t KindForError(NSError *error) {
    if (![error.domain isEqualToString:NSURLErrorDomain]) {
        return RustwebErrorOther;
    }
    switch (error.code) {
    case NSURLErrorServerCertificateUntrusted:
    case NSURLErrorServerCertificateHasBadDate:
    case NSURLErrorServerCertificateHasUnknownRoot:
    case NSURLErrorServerCertificateNotYetValid:
    case NSURLErrorClientCertificateRejected:
    case NSURLErrorClientCertificateRequired:
        return RustwebErrorCertificate;
    case NSURLErrorSecureConnectionFailed:
        return RustwebErrorTLS;
    case NSURLErrorCannotFindHost:
    case NSURLErrorDNSLookupFailed:
        return RustwebErrorDNS;
    case NSURLErrorCannotConnectToHost:
    case NSURLErrorNetworkConnectionLost:
        return RustwebErrorConnection;
    case NSURLErrorNotConnectedToInternet:
    case NSURLErrorDataNotAllowed:
    case NSURLErrorInternationalRoamingOff:
        return RustwebErrorOffline;
    case NSURLErrorTimedOut:
        return RustwebErrorTimeout;
    case NSURLErrorBadURL:
    case NSURLErrorUnsupportedURL:
        return RustwebErrorInvalidURL;
    case NSURLErrorHTTPTooManyRedirects:
        return RustwebErrorTooManyRedirects;
    case NSURLErrorRedirectToNonExistentLocation:
        return RustwebErrorRedirectBlocked;
    case NSURLErrorDataLengthExceedsMaximum:
        return RustwebErrorTooLarge;
    case NSURLErrorBadServerResponse:
    case NSURLErrorZeroByteResource:
    case NSURLErrorCannotDecodeRawData:
    case NSURLErrorCannotDecodeContentData:
    case NSURLErrorCannotParseResponse:
        return RustwebErrorBadResponse;
    case NSURLErrorNoPermissionsToReadFile:
    case NSURLErrorFileDoesNotExist:
    case NSURLErrorFileIsDirectory:
        // The system itself refuses a redirect to a local file.
        return RustwebErrorBlocked;
    case NSURLErrorCancelled:
        return RustwebErrorCancelled;
    default:
        return RustwebErrorOther;
    }
}

#pragma mark - In-memory HTTP cache

// A small private cache for a single browser process. It stores only complete 200 responses
// to GET requests that were not redirected, and it follows RFC 9111 for freshness,
// validators and no-store/no-cache. It never serves a stale entry without revalidating.
static const NSUInteger maxCacheBytes = 64 * 1024 * 1024;
static const NSUInteger maxCacheEntryBytes = 8 * 1024 * 1024;
static const NSUInteger maxCacheEntries = 256;
static const NSTimeInterval maxFreshness = 365.0 * 24 * 3600;
static const NSTimeInterval maxHeuristicFreshness = 3600;

@interface RustwebCacheEntry : NSObject
@property(nonatomic, strong) NSURL *url;
@property(nonatomic, copy) NSDictionary<NSString *, NSString *> *headers;
@property(nonatomic, copy) NSData *body;
@property(nonatomic, strong) NSDate *storedAt;
@property(nonatomic) NSTimeInterval lifetime;
@property(nonatomic) NSTimeInterval initialAge;
@property(nonatomic) uint64_t lastUsed;
@end

@implementation RustwebCacheEntry
- (NSHTTPURLResponse *)response {
    return [[NSHTTPURLResponse alloc] initWithURL:self.url
                                       statusCode:200
                                      HTTPVersion:@"HTTP/1.1"
                                     headerFields:self.headers];
}

- (BOOL)isFreshAt:(NSDate *)now {
    NSTimeInterval elapsed = [now timeIntervalSinceDate:self.storedAt];
    // A clock that moved backwards makes the entry's age unknowable.
    return elapsed >= 0 && self.initialAge + elapsed < self.lifetime;
}

- (NSString *)validator:(NSString *)name {
    NSString *value = self.headers[name];
    return value.length != 0 ? value : nil;
}
@end

static NSDate *ParseHTTPDate(NSString *value) {
    if (value.length == 0 || value.length > 64) {
        return nil;
    }
    NSDateFormatter *formatter = [[NSDateFormatter alloc] init];
    formatter.locale = [NSLocale localeWithLocaleIdentifier:@"en_US_POSIX"];
    formatter.timeZone = [NSTimeZone timeZoneForSecondsFromGMT:0];
    // IMF-fixdate, obsolete RFC 850, and asctime, https://www.rfc-editor.org/rfc/rfc9110#name-date-time-formats
    for (NSString *format in @[@"EEE, dd MMM yyyy HH:mm:ss zzz", @"EEEE, dd-MMM-yy HH:mm:ss zzz",
                               @"EEE MMM d HH:mm:ss yyyy"]) {
        formatter.dateFormat = format;
        NSDate *date = [formatter dateFromString:value];
        if (date != nil) {
            return date;
        }
    }
    return nil;
}

// Splits a Cache-Control field into lower-case directives. A directive without an argument
// maps to an empty string.
static NSDictionary<NSString *, NSString *> *ParseCacheControl(NSString *field) {
    NSMutableDictionary *directives = [NSMutableDictionary dictionary];
    if (field.length == 0 || field.length > 4096) {
        return directives;
    }
    NSMutableArray<NSString *> *parts = [NSMutableArray array];
    NSMutableString *current = [NSMutableString string];
    BOOL quoted = NO;
    for (NSUInteger index = 0; index < field.length; index++) {
        unichar character = [field characterAtIndex:index];
        if (quoted && character == '\\' && index + 1 < field.length) {
            [current appendFormat:@"%C%C", character, [field characterAtIndex:++index]];
            continue;
        }
        if (character == '"') {
            quoted = !quoted;
        }
        if (character == ',' && !quoted) {
            [parts addObject:[current copy]];
            [current setString:@""];
        } else {
            [current appendFormat:@"%C", character];
        }
    }
    [parts addObject:current];

    NSCharacterSet *space = [NSCharacterSet characterSetWithCharactersInString:@" \t"];
    for (NSString *part in parts) {
        NSString *trimmed = [part stringByTrimmingCharactersInSet:space];
        if (trimmed.length == 0) {
            continue;
        }
        NSRange equals = [trimmed rangeOfString:@"="];
        NSString *name = equals.location == NSNotFound ? trimmed : [trimmed substringToIndex:equals.location];
        NSString *argument = equals.location == NSNotFound ? @"" : [trimmed substringFromIndex:NSMaxRange(equals)];
        argument = [argument stringByTrimmingCharactersInSet:space];
        if (argument.length >= 2 && [argument hasPrefix:@"\""] && [argument hasSuffix:@"\""]) {
            argument = [argument substringWithRange:NSMakeRange(1, argument.length - 2)];
        }
        NSString *key = [[name stringByTrimmingCharactersInSet:space] lowercaseString];
        if (directives[key] == nil) {
            directives[key] = argument;
        }
    }
    return directives;
}

// delta-seconds are digits only. Anything else is treated as already stale (0).
static NSTimeInterval ParseDeltaSeconds(NSString *value) {
    if (value.length == 0) {
        return 0;
    }
    for (NSUInteger index = 0; index < value.length; index++) {
        unichar character = [value characterAtIndex:index];
        if (character < '0' || character > '9') {
            return 0;
        }
    }
    if (value.length > 9) {
        return maxFreshness;
    }
    return MIN((NSTimeInterval)value.longLongValue, maxFreshness);
}

// Returns NO when the response must not be stored.
static BOOL ComputeFreshness(NSDictionary<NSString *, NSString *> *headers, NSDate *now,
                             NSTimeInterval *lifetime, NSTimeInterval *age) {
    NSDictionary<NSString *, NSString *> *control = ParseCacheControl(headers[@"cache-control"]);
    if (control[@"no-store"] != nil) {
        return NO;
    }

    // Requests carry no varying headers except the Accept-Encoding the system manages, so
    // only a Vary naming exactly that is safe to ignore.
    NSString *vary = headers[@"vary"];
    if (vary.length != 0) {
        for (NSString *token in [vary componentsSeparatedByString:@","]) {
            NSString *name = [[token stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet] lowercaseString];
            if (name.length != 0 && ![name isEqualToString:@"accept-encoding"]) {
                return NO;
            }
        }
    }

    BOOL validator = headers[@"etag"].length != 0 || headers[@"last-modified"].length != 0;
    NSDate *date = ParseHTTPDate(headers[@"date"]) ?: now;
    NSTimeInterval fresh = 0;
    if (control[@"max-age"] != nil) {
        fresh = ParseDeltaSeconds(control[@"max-age"]);
    } else if (headers[@"expires"].length != 0) {
        NSDate *expires = ParseHTTPDate(headers[@"expires"]);
        fresh = expires == nil ? 0 : MIN(MAX(0, [expires timeIntervalSinceDate:date]), maxFreshness);
    } else if (headers[@"last-modified"].length != 0) {
        NSDate *modified = ParseHTTPDate(headers[@"last-modified"]);
        if (modified != nil) {
            fresh = MIN(0.1 * MAX(0, [date timeIntervalSinceDate:modified]), maxHeuristicFreshness);
        }
    }
    NSString *pragma = headers[@"pragma"].lowercaseString;
    if (control[@"no-cache"] != nil || (headers[@"cache-control"] == nil && [pragma containsString:@"no-cache"])) {
        fresh = 0;
    }
    if (fresh <= 0 && !validator) {
        return NO;
    }

    *lifetime = fresh;
    *age = MAX(ParseDeltaSeconds(headers[@"age"]), MAX(0, [now timeIntervalSinceDate:date]));
    return YES;
}

static NSMutableDictionary<NSString *, RustwebCacheEntry *> *CacheStore(void) {
    static NSMutableDictionary *store;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ store = [NSMutableDictionary dictionary]; });
    return store;
}

static NSString *CacheKey(NSURL *url, BOOL fixture) {
    NSURLComponents *components = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:YES];
    components.fragment = nil;
    // Fixture trust is not the system's trust, so those entries must never serve a normal fetch.
    return [(fixture ? @"fixture:" : @"") stringByAppendingString:components.string ?: url.absoluteString];
}

static RustwebCacheEntry *CacheLookup(NSString *key) {
    NSMutableDictionary *store = CacheStore();
    @synchronized (store) {
        RustwebCacheEntry *entry = store[key];
        entry.lastUsed = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        return entry;
    }
}

static void CacheInsert(NSString *key, RustwebCacheEntry *entry) {
    NSMutableDictionary<NSString *, RustwebCacheEntry *> *store = CacheStore();
    @synchronized (store) {
        entry.lastUsed = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        store[key] = entry;
        NSUInteger total = 0;
        for (RustwebCacheEntry *candidate in store.allValues) {
            total += candidate.body.length;
        }
        while (store.count > maxCacheEntries || total > maxCacheBytes) {
            NSString *oldestKey = nil;
            uint64_t oldest = UINT64_MAX;
            for (NSString *candidateKey in store) {
                if (store[candidateKey].lastUsed < oldest) {
                    oldest = store[candidateKey].lastUsed;
                    oldestKey = candidateKey;
                }
            }
            if (oldestKey == nil) {
                break;
            }
            total -= store[oldestKey].body.length;
            [store removeObjectForKey:oldestKey];
        }
    }
}

// The stored header names are lower-case and describe the decoded body that we keep.
static NSDictionary<NSString *, NSString *> *StoredHeaders(NSDictionary *source, NSUInteger bodyLength,
                                                          NSDictionary<NSString *, NSString *> *base) {
    NSMutableDictionary<NSString *, NSString *> *headers = [NSMutableDictionary dictionaryWithDictionary:base ?: @{}];
    for (id name in source) {
        NSString *value = source[name];
        if (![name isKindOfClass:NSString.class] || ![value isKindOfClass:NSString.class]) {
            continue;
        }
        NSString *lower = [name lowercaseString];
        // These describe the transfer, not the stored representation.
        if ([@[@"content-encoding", @"content-length", @"transfer-encoding", @"connection", @"keep-alive",
               @"content-range"] containsObject:lower]) {
            continue;
        }
        // A 304 must not replace the representation's own type.
        if (base != nil && [lower isEqualToString:@"content-type"]) {
            continue;
        }
        headers[lower] = value;
    }
    headers[@"content-length"] = [NSString stringWithFormat:@"%lu", (unsigned long)bodyLength];
    return headers;
}

static RustwebCacheEntry *MakeCacheEntry(NSHTTPURLResponse *response, NSData *body) {
    if (response.statusCode != 200 || body.length > maxCacheEntryBytes) {
        return nil;
    }
    NSDictionary *headers = StoredHeaders(response.allHeaderFields, body.length, nil);
    NSDate *now = [NSDate date];
    NSTimeInterval lifetime = 0;
    NSTimeInterval age = 0;
    if (!ComputeFreshness(headers, now, &lifetime, &age)) {
        return nil;
    }
    RustwebCacheEntry *entry = [[RustwebCacheEntry alloc] init];
    entry.url = response.URL;
    entry.headers = headers;
    entry.body = [body copy];
    entry.storedAt = now;
    entry.lifetime = lifetime;
    entry.initialAge = age;
    return entry;
}

// Applies the headers of a 304 response. Returns NO when the refreshed entry may no longer be kept.
static BOOL RefreshCacheEntry(RustwebCacheEntry *entry, NSHTTPURLResponse *notModified) {
    NSDictionary *headers = StoredHeaders(notModified.allHeaderFields, entry.body.length, entry.headers);
    NSDate *now = [NSDate date];
    NSTimeInterval lifetime = 0;
    NSTimeInterval age = 0;
    if (!ComputeFreshness(headers, now, &lifetime, &age)) {
        return NO;
    }
    entry.headers = headers;
    entry.storedAt = now;
    entry.lifetime = lifetime;
    entry.initialAge = age;
    return YES;
}

void rustweb_clear_cache(void) {
    NSMutableDictionary *store = CacheStore();
    @synchronized (store) {
        [store removeAllObjects];
    }
}

#pragma mark - Session delegate

@interface RustwebFetchDelegate : NSObject <NSURLSessionDataDelegate>
@property(nonatomic, strong) dispatch_semaphore_t completed;
@property(nonatomic, strong) NSMutableData *body;
@property(nonatomic, strong) NSHTTPURLResponse *response;
@property(nonatomic, copy) NSString *failure;
@property(nonatomic) uint8_t failureKind;
@property(nonatomic, copy) NSData *fixtureRoot;
@property(nonatomic, strong) NSURL *scriptOrigin;
@property(nonatomic, strong) RustwebCacheEntry *cached;
@property(nonatomic, copy) NSString *cacheKey;
@property(nonatomic) uint8_t cacheState;
@property(nonatomic, copy) NSString *protocolName;
@property(nonatomic) NSUInteger redirects;
@property(nonatomic) uint64_t startedAt;
@property(nonatomic) uint64_t headersAt;
@end

@implementation RustwebFetchDelegate
// The first failure wins, because later callbacks only report that the task was cancelled.
- (void)fail:(uint8_t)kind message:(NSString *)message {
    if (self.failure == nil) {
        self.failure = message;
        self.failureKind = kind;
    }
}

// Applies the response policy to a live or cached response. Returns NO and records a failure
// when the response may not be used. `knownLength` is the decoded length of a cached body, or -1.
- (BOOL)acceptResponse:(NSHTTPURLResponse *)http knownLength:(int64_t)knownLength {
    if (self.scriptOrigin != nil) {
        if (!SharesHTTPSOrigin(http.URL, self.scriptOrigin)) {
            [self fail:RustwebErrorBlocked message:@"script response did not come from the document's HTTPS origin"];
        } else if (http.statusCode < 200 || http.statusCode >= 300) {
            [self fail:RustwebErrorBadResponse
               message:[NSString stringWithFormat:@"script returned HTTP %ld", (long)http.statusCode]];
        } else if (!IsJavaScriptContentType([http valueForHTTPHeaderField:@"Content-Type"])) {
            [self fail:RustwebErrorBlocked message:@"script response must have a JavaScript Content-Type"];
        } else if (knownLength > (int64_t)maxScriptBodyBytes) {
            [self fail:RustwebErrorTooLarge message:@"script response body exceeds 256 KiB"];
        } else {
            NSString *encoding = [http valueForHTTPHeaderField:@"Content-Encoding"];
            BOOL identity = encoding.length == 0 || [encoding caseInsensitiveCompare:@"identity"] == NSOrderedSame;
            if (identity && http.expectedContentLength > (int64_t)maxScriptBodyBytes) {
                [self fail:RustwebErrorTooLarge message:@"script response body exceeds 256 KiB"];
            }
        }
    } else if (http.expectedContentLength > (int64_t)maxBodyBytes || knownLength > (int64_t)maxBodyBytes) {
        [self fail:RustwebErrorTooLarge message:@"response body exceeds 32 MiB"];
    }
    return self.failure == nil;
}

- (void)URLSession:(NSURLSession *)session
                         task:(NSURLSessionTask *)task
   willPerformHTTPRedirection:(NSHTTPURLResponse *)response
                   newRequest:(NSURLRequest *)request
            completionHandler:(void (^)(NSURLRequest *))completionHandler {
    if (!IsHTTPSURL(request.URL)) {
        [self fail:RustwebErrorRedirectBlocked
           message:@"redirect does not point to an HTTPS URL without credentials"];
    } else if (self.scriptOrigin != nil && !SharesHTTPSOrigin(request.URL, self.scriptOrigin)) {
        [self fail:RustwebErrorBlocked message:@"script redirect must stay on the document's HTTPS origin"];
    } else if (self.fixtureRoot != nil && !IsLoopbackHost(request.URL.host)) {
        [self fail:RustwebErrorRedirectBlocked message:@"fixture requests may only redirect to a loopback host"];
    } else if (self.redirects >= maxRedirects) {
        [self fail:RustwebErrorTooManyRedirects message:@"too many redirects"];
    } else {
        self.redirects += 1;
    }

    // Send a fresh request, so validators from the first URL do not follow a redirect elsewhere.
    self.cached = nil;
    NSURLRequest *next = nil;
    if (self.failure == nil) {
        NSMutableURLRequest *clean = [NSMutableURLRequest requestWithURL:request.URL];
        clean.HTTPShouldHandleCookies = NO;
        clean.cachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
        clean.timeoutInterval = request.timeoutInterval;
        next = clean;
    }
    completionHandler(next);
    if (self.failure != nil) {
        [task cancel];
    }
}

- (void)URLSession:(NSURLSession *)session
              dataTask:(NSURLSessionDataTask *)task
    didReceiveResponse:(NSURLResponse *)response
     completionHandler:(void (^)(NSURLSessionResponseDisposition))completionHandler {
    if (self.failure == nil && ![response isKindOfClass:[NSHTTPURLResponse class]]) {
        [self fail:RustwebErrorBadResponse message:@"the server did not return an HTTP response"];
    }

    NSHTTPURLResponse *http = self.failure == nil ? (NSHTTPURLResponse *)response : nil;
    if (http != nil && http.statusCode == 304 && self.cached != nil &&
        [CacheKey(http.URL, self.fixtureRoot != nil) isEqualToString:self.cacheKey]) {
        // The server confirmed the stored representation. Serve it with the updated headers.
        RustwebCacheEntry *entry = self.cached;
        BOOL keep = RefreshCacheEntry(entry, http);
        http = [entry response];
        if (keep) {
            CacheInsert(self.cacheKey, entry);
        }
        if ([self acceptResponse:http knownLength:(int64_t)entry.body.length]) {
            self.body = [NSMutableData dataWithData:entry.body];
            self.cacheState = RustwebCacheRevalidated;
        }
    } else if (http != nil) {
        [self acceptResponse:http knownLength:-1];
    }

    if (self.failure != nil) {
        completionHandler(NSURLSessionResponseCancel);
        return;
    }

    self.response = http;
    self.headersAt = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    completionHandler(NSURLSessionResponseAllow);
}

- (void)URLSession:(NSURLSession *)session
          dataTask:(NSURLSessionDataTask *)task
    didReceiveData:(NSData *)data {
    if (self.failure != nil || self.cacheState == RustwebCacheRevalidated) {
        return;
    }

    // NSURLSession has already inflated gzip, deflate and brotli, so this also bounds a
    // decompression bomb by the size of the decoded body.
    NSUInteger limit = self.scriptOrigin == nil ? maxBodyBytes : maxScriptBodyBytes;
    if (data.length > limit - self.body.length) {
        [self fail:RustwebErrorTooLarge
           message:self.scriptOrigin == nil ? @"response body exceeds 32 MiB" : @"script response body exceeds 256 KiB"];
        [task cancel];
        return;
    }

    [self.body appendData:data];
}

- (void)URLSession:(NSURLSession *)session
                  task:(NSURLSessionTask *)task
    didFinishCollectingMetrics:(NSURLSessionTaskMetrics *)metrics {
    self.protocolName = metrics.transactionMetrics.lastObject.networkProtocolName;
}

- (void)URLSession:(NSURLSession *)session
                    task:(NSURLSessionTask *)task
    didCompleteWithError:(NSError *)error {
    if (self.failure == nil && error != nil) {
        [self fail:KindForError(error) message:error.localizedDescription];
    }
    if (self.failure == nil && self.response == nil) {
        [self fail:RustwebErrorBadResponse message:@"the request ended before receiving an HTTP response"];
    }

    if (self.failure == nil && self.cacheState == RustwebCacheNetwork && self.redirects == 0 &&
        [CacheKey(self.response.URL, self.fixtureRoot != nil) isEqualToString:self.cacheKey]) {
        RustwebCacheEntry *entry = MakeCacheEntry(self.response, self.body);
        if (entry != nil) {
            CacheInsert(self.cacheKey, entry);
        }
    }

    dispatch_semaphore_signal(self.completed);
}

- (void)URLSession:(NSURLSession *)session
     didReceiveChallenge:(NSURLAuthenticationChallenge *)challenge
       completionHandler:(void (^)(NSURLSessionAuthChallengeDisposition, NSURLCredential *))completionHandler {
    NSURLProtectionSpace *space = challenge.protectionSpace;
    if (![space.authenticationMethod isEqualToString:NSURLAuthenticationMethodServerTrust]) {
        // Basic, Digest, NTLM, Negotiate (Kerberos) and client certificates would let any site
        // use the user's identity. Decline them all, so the page sees its own 401 instead.
        completionHandler(NSURLSessionAuthChallengeRejectProtectionSpace, nil);
        return;
    }
    if (self.fixtureRoot == nil) {
        completionHandler(NSURLSessionAuthChallengePerformDefaultHandling, nil);
        return;
    }

    // Only the Rust test entry point supplies a fixture anchor. Keep the TLS server
    // trust policy, including hostname evaluation, and never alter the system trust store.
    SecTrustRef trust = space.serverTrust;
    if (trust != NULL && IsLoopbackHost(space.host)) {
        SecCertificateRef anchor = SecCertificateCreateWithData(NULL, (__bridge CFDataRef)self.fixtureRoot);
        if (anchor != NULL) {
            NSArray *anchors = @[(__bridge id)anchor];
            BOOL valid = SecTrustSetAnchorCertificates(trust, (__bridge CFArrayRef)anchors) == errSecSuccess &&
                         SecTrustSetAnchorCertificatesOnly(trust, true) == errSecSuccess &&
                         SecTrustSetNetworkFetchAllowed(trust, false) == errSecSuccess &&
                         SecTrustEvaluateWithError(trust, NULL);
            CFRelease(anchor);
            if (valid) {
                completionHandler(NSURLSessionAuthChallengeUseCredential, [NSURLCredential credentialForTrust:trust]);
                return;
            }
        }
    }

    [self fail:RustwebErrorCertificate message:@"local HTTPS fixture failed certificate verification"];
    completionHandler(NSURLSessionAuthChallengeCancelAuthenticationChallenge, nil);
}
@end

static RustwebBytes BytesForData(NSData *data) {
    return (RustwebBytes){ .data = data.bytes, .len = data.length };
}

static void WriteResult(RustwebFetchResponse *out, RustwebFetchDelegate *delegate, NSString *failure,
                        uint8_t failureKind) {
    NSHTTPURLResponse *response = failure == nil ? delegate.response : nil;
    NSString *contentType = [response valueForHTTPHeaderField:@"Content-Type"] ?: response.MIMEType;
    NSData *urlData = [response.URL.absoluteString dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *typeData = [contentType dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *errorData = [failure dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *protocolData = [delegate.protocolName dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *body = response == nil ? [NSData data] : [delegate.body copy];
    BOOL hasTiming = response != nil && delegate.startedAt != 0 && delegate.headersAt >= delegate.startedAt;

    // Hold the backing bytes across the autorelease pool and until Rust copies them.
    out->owner = CFBridgingRetain(@[urlData, typeData, body, errorData, protocolData]);
    out->url = BytesForData(urlData);
    out->content_type = BytesForData(typeData);
    out->body = BytesForData(body);
    out->error = BytesForData(errorData);
    out->protocol = BytesForData(protocolData);
    out->status = (uint16_t)response.statusCode;
    out->restricts_scripts = [response valueForHTTPHeaderField:@"Content-Security-Policy"] != nil;
    out->has_headers_elapsed = hasTiming;
    out->headers_elapsed_nanos = hasTiming ? delegate.headersAt - delegate.startedAt : 0;
    out->error_kind = failure == nil ? 0 : (failureKind != 0 ? failureKind : RustwebErrorOther);
    out->cache_state = delegate.cacheState;
}

static void WriteFailure(RustwebFetchResponse *out, uint8_t kind, NSString *message) {
    WriteResult(out, nil, message, kind);
}

void rustweb_fetch(RustwebBytes rawURL, RustwebBytes rawDocumentURL, RustwebBytes fixtureRoot,
                   RustwebFetchResponse *out) {
    @autoreleasepool {
        NSURL *documentURL = nil;
        if (rawDocumentURL.len != 0) {
            documentURL = ParseURL(rawDocumentURL, nil);
            if (!IsHTTPSURL(documentURL)) {
                WriteFailure(out, RustwebErrorInvalidURL, @"expected an absolute HTTPS document URL without credentials");
                return;
            }
        }

        NSURL *url = ParseURL(rawURL, documentURL);
        if (documentURL != nil && !SharesHTTPSOrigin(url, documentURL)) {
            WriteFailure(out, RustwebErrorBlocked,
                         @"script URL must share the document's HTTPS origin without credentials");
            return;
        }
        if (!IsHTTPSURL(url)) {
            BOOL otherScheme = url.scheme.length != 0 && [url.scheme caseInsensitiveCompare:@"https"] != NSOrderedSame;
            WriteFailure(out, otherScheme ? RustwebErrorInsecureScheme : RustwebErrorInvalidURL,
                         @"expected an absolute HTTPS URL without credentials");
            return;
        }

        RustwebFetchDelegate *delegate = [RustwebFetchDelegate new];
        delegate.scriptOrigin = documentURL;
        if (fixtureRoot.len != 0) {
            if (!IsLoopbackHost(url.host)) {
                WriteFailure(out, RustwebErrorBlocked, @"fixture certificates are restricted to loopback hosts");
                return;
            }

            delegate.fixtureRoot = [NSData dataWithBytes:fixtureRoot.data length:fixtureRoot.len];
        }
        delegate.completed = dispatch_semaphore_create(0);
        delegate.body = [NSMutableData data];
        delegate.cacheKey = CacheKey(url, delegate.fixtureRoot != nil);

        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
        request.HTTPShouldHandleCookies = NO;
        request.cachePolicy = NSURLRequestReloadIgnoringLocalCacheData;

        RustwebCacheEntry *entry = CacheLookup(delegate.cacheKey);
        if (entry != nil && [entry isFreshAt:[NSDate date]]) {
            NSHTTPURLResponse *cachedResponse = [entry response];
            if ([delegate acceptResponse:cachedResponse knownLength:(int64_t)entry.body.length]) {
                delegate.response = cachedResponse;
                delegate.body = [NSMutableData dataWithData:entry.body];
                delegate.cacheState = RustwebCacheFresh;
            }
            WriteResult(out, delegate, delegate.failure, delegate.failureKind);
            return;
        }
        if (entry != nil) {
            NSString *etag = [entry validator:@"etag"];
            NSString *modified = [entry validator:@"last-modified"];
            if (etag != nil) {
                [request setValue:etag forHTTPHeaderField:@"If-None-Match"];
            }
            if (modified != nil) {
                [request setValue:modified forHTTPHeaderField:@"If-Modified-Since"];
            }
            if (etag != nil || modified != nil) {
                delegate.cached = entry;
            }
        }

        BOOL fixture = delegate.fixtureRoot != nil;
        NSTimeInterval idle = fixture ? fixtureIdleTimeout : idleTimeout;
        NSTimeInterval resource = fixture ? fixtureResourceTimeout
                                          : (documentURL != nil ? scriptResourceTimeout : pageResourceTimeout);
        request.timeoutInterval = idle;

        NSURLSessionConfiguration *configuration = [NSURLSessionConfiguration ephemeralSessionConfiguration];
        configuration.timeoutIntervalForRequest = idle;
        configuration.timeoutIntervalForResource = resource;
        configuration.requestCachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
        configuration.URLCache = nil;
        // Gust keeps no cookie jar and never sends cookies: no site can track or impersonate
        // the user until origin-scoped cookie handling exists.
        configuration.HTTPCookieStorage = nil;
        configuration.HTTPShouldSetCookies = NO;
        configuration.HTTPCookieAcceptPolicy = NSHTTPCookieAcceptPolicyNever;
        configuration.URLCredentialStorage = nil;
        configuration.waitsForConnectivity = NO;
        configuration.TLSMinimumSupportedProtocolVersion = tls_protocol_version_TLSv12;

        // A nil delegate queue gives the session a private serial queue. It can deliver
        // callbacks while either the command-line main thread or a worker waits here.
        NSURLSession *session = [NSURLSession sessionWithConfiguration:configuration delegate:delegate delegateQueue:nil];
        NSURLSessionDataTask *task = [session dataTaskWithRequest:request];
        delegate.startedAt = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        [task resume];

        dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)((resource + 2) * NSEC_PER_SEC));
        if (dispatch_semaphore_wait(delegate.completed, deadline) != 0) {
            [session invalidateAndCancel];
            WriteFailure(out, RustwebErrorTimeout, @"HTTPS request timed out");
            return;
        }

        [session finishTasksAndInvalidate];
        WriteResult(out, delegate, delegate.failure, delegate.failureKind);
    }
}

void rustweb_release_fetch_response(const void *owner) {
    CFRelease(owner);
}
