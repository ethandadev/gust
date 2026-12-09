#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <Security/SecProtocolTypes.h>
#import <dispatch/dispatch.h>
#import "downloads.h"
#import "test-hooks.h"
#include <arpa/inet.h>
#include <stdint.h>
#include <string.h>
#include <time.h>

typedef struct {
    const uint8_t *data;
    size_t len;
} RustwebBytes;

// Keep this layout identical to NativeResponse in crates/gust-net/src/net.rs.
typedef struct {
    const void *owner;
    RustwebBytes url;
    RustwebBytes content_type;
    RustwebBytes body;
    RustwebBytes error;
    RustwebBytes protocol;
    RustwebBytes csp;
    // Every response header as "Name: value\n" lines; filled only for rustweb_request.
    RustwebBytes headers;
    uint64_t headers_elapsed_nanos;
    uint16_t status;
    uint8_t has_headers_elapsed;
    uint8_t restricts_scripts;
    uint8_t restricts_styles;
    uint8_t restricts_forms;
    uint8_t restricts_sockets;
    uint8_t restricts_media;
    uint8_t error_kind;
    uint8_t cache_state;
} RustwebFetchResponse;

// The cookie jar lives in Rust (crates/gust-net/src/cookies.rs); the loader reaches it through
// these functions so every request and every redirect hop applies the same rules.
typedef size_t (*RustwebCookieHeaderFn)(const void *jar, const uint8_t *url, size_t urlLength,
                                        const uint8_t *site, size_t siteLength,
                                        const uint8_t *initiator, size_t initiatorLength,
                                        uint8_t flags, uint8_t *buffer, size_t capacity);
typedef void (*RustwebCookieStoreFn)(const void *jar, const uint8_t *url, size_t urlLength,
                                     const uint8_t *site, size_t siteLength,
                                     const uint8_t *initiator, size_t initiatorLength,
                                     uint8_t flags, const uint8_t *setCookie, size_t setCookieLength);
typedef bool (*RustwebSameSiteFn)(const uint8_t *first, size_t firstLength, const uint8_t *second,
                                  size_t secondLength);
enum {
    RustwebCookieSafeMethod = 1,
    RustwebCookieTopLevel = 2,
    RustwebCookieChainCrossSite = 4,
};

// Keep this layout identical to NativeOptions in crates/gust-net/src/net.rs.
typedef struct {
    RustwebBytes user_agent;
    RustwebBytes accept_language;
    RustwebBytes initiator;
    const void *cookie_jar;
    RustwebCookieHeaderFn cookie_header;
    RustwebCookieStoreFn cookie_store;
    RustwebSameSiteFn cookie_same_site;
} RustwebOptions;

// Keep these values identical to ErrorKind::from_native in crates/gust-net/src/net.rs.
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

// Keep these values identical to CacheState in crates/gust-net/src/net.rs.
enum {
    RustwebCacheNetwork = 0,
    RustwebCacheFresh = 1,
    RustwebCacheRevalidated = 2,
};

static const NSUInteger maxBodyBytes = 32 * 1024 * 1024;
// Per body, measured after decompression. A page needs several scripts; YouTube's mobile player
// script alone is about 2 MiB and the desktop one about 10 MiB. The renderer enforces a smaller
// total per document, and the JavaScript engine its own limit on one source.
static const NSUInteger maxScriptBodyBytes = 16 * 1024 * 1024;
static const NSUInteger maxStylesheetBodyBytes = 2 * 1024 * 1024;
static const NSUInteger maxURLBytes = 32 * 1024;
static const NSUInteger maxRedirects = 10;
static const NSTimeInterval idleTimeout = 10;
static const NSTimeInterval resourceTimeout = 30;
// A page may request several subresources in a row, and a script can be megabytes.
static const NSTimeInterval subresourceDeadline = 20;
// Fixture requests exist only in tests, which exercise the timeouts on purpose.
static const NSTimeInterval fixtureIdleTimeout = 3;
static const NSTimeInterval fixtureDeadline = 6;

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

// Whether a host names the local machine or a private network: loopback, link-local, RFC 1918 and
// unique-local addresses, `localhost`, and names that can only resolve inside a network (single
// label, `.local`, `.internal`, `.home.arpa`). Only the literal host is examined, so a public
// name that resolves to a private address (DNS rebinding) is not caught here.
static BOOL IsPrivateNetworkHost(NSString *host) {
    NSString *name = host.lowercaseString;
    if ([name hasPrefix:@"["] && [name hasSuffix:@"]"]) {
        name = [name substringWithRange:NSMakeRange(1, name.length - 2)];
    }
    if ([name hasSuffix:@"."]) {
        name = [name substringToIndex:name.length - 1];
    }
    struct in_addr v4;
    struct in6_addr v6;
    if (inet_pton(AF_INET, name.UTF8String, &v4) == 1) {
        uint32_t a = ntohl(v4.s_addr);
        return (a >> 24) == 0 || (a >> 24) == 10 || (a >> 24) == 127 || (a >> 16) == 0xa9fe ||
               (a >> 20) == 0xac1 || (a >> 16) == 0xc0a8 || (a >> 22) == 0x191;
    }
    if (inet_pton(AF_INET6, name.UTF8String, &v6) == 1) {
        const uint8_t *b = v6.s6_addr;
        static const uint8_t zero[10] = {0};
        BOOL mapped = memcmp(b, zero, 10) == 0 && b[10] == 0xff && b[11] == 0xff;
        BOOL unspecified = memcmp(b, zero, 10) == 0 && b[10] == 0 && b[11] == 0 && b[12] == 0 && b[13] == 0 &&
                           b[14] == 0 && (b[15] == 0 || b[15] == 1);
        if (mapped) {
            return b[12] == 0 || b[12] == 10 || b[12] == 127 || (b[12] == 169 && b[13] == 254) ||
                   (b[12] == 172 && (b[13] & 0xf0) == 16) || (b[12] == 192 && b[13] == 168);
        }
        return unspecified || (b[0] & 0xfe) == 0xfc || (b[0] == 0xfe && (b[1] & 0xc0) == 0x80);
    }
    return [name isEqualToString:@"localhost"] || [name hasSuffix:@".localhost"] || [name hasSuffix:@".local"] ||
           [name hasSuffix:@".internal"] || [name hasSuffix:@".home.arpa"] || [name rangeOfString:@"."].location == NSNotFound;
}

// Where a document's script or stylesheet may come from. Any HTTPS origin is allowed, the way
// <script src> works everywhere, but a page on the public internet may not aim the browser at the
// user's own machine or network: that would turn every page into a probe of the local network
// (and a script served by a local service would run with the page's authority).
static BOOL AllowsSubresourceTarget(NSURL *target, NSURL *document) {
    if (!IsHTTPSURL(target) || !IsHTTPSURL(document)) {
        return NO;
    }
    return !IsPrivateNetworkHost(target.host) || IsPrivateNetworkHost(document.host);
}

static NSString *ContentTypeEssence(NSString *contentType) {
    if (contentType.length == 0) {
        return nil;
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
            return nil;
        }
    }
    if (quoted) {
        return nil;
    }
    NSRange semicolon = [contentType rangeOfString:@";"];
    NSString *essence = semicolon.location == NSNotFound ? contentType : [contentType substringToIndex:semicolon.location];
    return [[essence stringByTrimmingCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@" \t"]] lowercaseString];
}

static BOOL IsJavaScriptContentType(NSString *essence) {
    // JavaScript MIME type essences, https://mimesniff.spec.whatwg.org/#javascript-mime-type
    return essence != nil && [@[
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
    return [name isEqualToString:@"localhost"] || [name hasSuffix:@".localhost"] ||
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

static void CacheRemove(NSString *key) {
    NSMutableDictionary *store = CacheStore();
    @synchronized (store) {
        [store removeObjectForKey:key];
    }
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
@property(nonatomic, strong) NSURL *origin;
@property(nonatomic, strong) NSURL *formOrigin;
@property(nonatomic) BOOL loadsStylesheet;
@property(nonatomic, strong) RustwebCacheEntry *cached;
@property(nonatomic, copy) NSString *cacheKey;
@property(nonatomic) BOOL cacheable;
@property(nonatomic) uint8_t cacheState;
@property(nonatomic, copy) NSString *protocolName;
@property(nonatomic) NSUInteger redirects;
@property(nonatomic) uint64_t startedAt;
@property(nonatomic) uint64_t headersAt;
// Cookies. Foundation's own storage is off; these call into the Rust jar. With no jar the request
// sends and stores nothing.
@property(nonatomic) const void *cookieJar;
@property(nonatomic) RustwebCookieHeaderFn cookieHeader;
@property(nonatomic) RustwebCookieStoreFn cookieStore;
@property(nonatomic) RustwebSameSiteFn cookieSameSite;
@property(nonatomic, copy) NSString *initiator;
@property(nonatomic, copy) NSString *documentString;
@property(nonatomic) BOOL topLevel;
@property(nonatomic) BOOL chainCrossSite;
// A request made through rustweb_request: the Rust caller applies CORS and follows redirects.
@property(nonatomic) BOOL apiRequest;
@end

@implementation RustwebFetchDelegate
- (BOOL)keepsCookies {
    return self.cookieJar != NULL && self.cookieHeader != NULL && self.cookieStore != NULL;
}

- (uint8_t)cookieFlagsForMethod:(NSString *)method {
    uint8_t flags = 0;
    if ([method isEqualToString:@"GET"] || [method isEqualToString:@"HEAD"]) flags |= RustwebCookieSafeMethod;
    if (self.topLevel) flags |= RustwebCookieTopLevel;
    if (self.chainCrossSite) flags |= RustwebCookieChainCrossSite;
    return flags;
}

// The site third-party cookie rules compare against: the document for a subresource, the
// requested URL itself for a navigation.
- (NSString *)siteForCookiesOfURL:(NSURL *)url {
    return self.topLevel ? url.absoluteString : (self.documentString ?: url.absoluteString);
}

// The Cookie header for `url`, or nil when none applies.
- (NSString *)cookieHeaderForURL:(NSURL *)url method:(NSString *)method {
    if (![self keepsCookies]) return nil;
    NSData *target = [url.absoluteString dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *site = [[self siteForCookiesOfURL:url] dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *initiator = [(self.initiator ?: @"") dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    uint8_t flags = [self cookieFlagsForMethod:method];
    uint8_t stack[4096];
    size_t needed = self.cookieHeader(self.cookieJar, target.bytes, target.length, site.bytes, site.length,
                                      initiator.bytes, initiator.length, flags, stack, sizeof stack);
    if (needed == 0) return nil;
    if (needed <= sizeof stack) {
        return [[NSString alloc] initWithBytes:stack length:needed encoding:NSUTF8StringEncoding];
    }
    NSMutableData *large = [NSMutableData dataWithLength:needed];
    needed = self.cookieHeader(self.cookieJar, target.bytes, target.length, site.bytes, site.length,
                               initiator.bytes, initiator.length, flags, large.mutableBytes, large.length);
    if (needed == 0 || needed > large.length) return nil;
    return [[NSString alloc] initWithBytes:large.bytes length:needed encoding:NSUTF8StringEncoding];
}

// Stores the cookies a response set. Foundation joins repeated Set-Cookie fields with commas and
// the Rust side splits them again without breaking Expires dates.
- (void)storeCookiesFromResponse:(NSHTTPURLResponse *)response {
    if (![self keepsCookies] || response.URL == nil) return;
    NSString *header = [response valueForHTTPHeaderField:@"Set-Cookie"];
    if (header.length == 0) return;
    NSData *target = [response.URL.absoluteString dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *site = [[self siteForCookiesOfURL:response.URL] dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *initiator = [(self.initiator ?: @"") dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *cookies = [header dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    self.cookieStore(self.cookieJar, target.bytes, target.length, site.bytes, site.length, initiator.bytes,
                     initiator.length, [self cookieFlagsForMethod:@"GET"], cookies.bytes, cookies.length);
}

- (NSString *)subresourceName {
    return self.loadsStylesheet ? @"stylesheet" : @"script";
}

- (NSUInteger)bodyLimit {
    if (self.apiRequest || self.origin == nil) return maxBodyBytes;
    return self.loadsStylesheet ? maxStylesheetBodyBytes : maxScriptBodyBytes;
}

- (NSString *)bodyLimitError {
    return self.apiRequest || self.origin == nil ? @"response body exceeds 32 MiB" :
        [NSString stringWithFormat:@"%@ response body exceeds %@", self.subresourceName,
                                   self.loadsStylesheet ? @"2 MiB" : @"16 MiB"];
}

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
    if (self.apiRequest) {
        // No type or status policy: the page's code decides what to do with the response. Only the
        // network-position and size rules apply.
        if (self.origin != nil && !AllowsSubresourceTarget(http.URL, self.origin)) {
            [self fail:RustwebErrorBlocked
               message:@"response did not come from an allowed HTTPS location "
                        "(a public page may not load from a private network address)"];
        } else if (knownLength > (int64_t)maxBodyBytes || http.expectedContentLength > (int64_t)maxBodyBytes) {
            [self fail:RustwebErrorTooLarge message:self.bodyLimitError];
        }
        return self.failure == nil;
    }
    if (self.origin != nil) {
        NSString *essence = ContentTypeEssence([http valueForHTTPHeaderField:@"Content-Type"]);
        BOOL validType = self.loadsStylesheet ? [essence isEqualToString:@"text/css"] : IsJavaScriptContentType(essence);
        if (!AllowsSubresourceTarget(http.URL, self.origin)) {
            [self fail:RustwebErrorBlocked
               message:[NSString stringWithFormat:@"%@ response did not come from an allowed HTTPS location "
                                                   "(a public page may not load from a private network address)",
                                                  self.subresourceName]];
        } else if (http.statusCode < 200 || http.statusCode >= 300) {
            [self fail:RustwebErrorBadResponse
               message:[NSString stringWithFormat:@"%@ returned HTTP %ld", self.subresourceName,
                                                  (long)http.statusCode]];
        } else if (!validType) {
            [self fail:RustwebErrorBlocked
               message:self.loadsStylesheet ? @"stylesheet response must have a text/css Content-Type" :
                                              @"script response must have a JavaScript Content-Type"];
        } else if (knownLength > (int64_t)self.bodyLimit) {
            [self fail:RustwebErrorTooLarge message:self.bodyLimitError];
        } else {
            NSString *encoding = [http valueForHTTPHeaderField:@"Content-Encoding"];
            BOOL identity = encoding.length == 0 || [encoding caseInsensitiveCompare:@"identity"] == NSOrderedSame;
            if (identity && http.expectedContentLength > (int64_t)self.bodyLimit) {
                [self fail:RustwebErrorTooLarge message:self.bodyLimitError];
            }
        }
    } else if (self.formOrigin == nil && GustDownloadsClaimResponse(http, nil)) {
        // An attachment or a type Gust cannot display: the downloads manager now owns it. Nothing is
        // claimed until the browser window opts in, so `gust fetch` still prints bodies. A form POST
        // is never claimed, because the manager can only repeat a GET.
        [self fail:RustwebErrorCancelled message:GustDownloadHandedOffMessage];
    } else if (http.expectedContentLength > (int64_t)maxBodyBytes || knownLength > (int64_t)maxBodyBytes) {
        [self fail:RustwebErrorTooLarge message:self.bodyLimitError];
    }
    return self.failure == nil;
}

- (void)URLSession:(NSURLSession *)session
                         task:(NSURLSessionTask *)task
   willPerformHTTPRedirection:(NSHTTPURLResponse *)response
                   newRequest:(NSURLRequest *)request
            completionHandler:(void (^)(NSURLRequest *))completionHandler {
    if (self.apiRequest) {
        // The Rust caller follows redirects itself, so each hop gets its own CORS, credential and
        // cookie decisions. Delivering nil makes the redirect response the result.
        completionHandler(nil);
        return;
    }
    if (!IsHTTPSURL(request.URL)) {
        [self fail:RustwebErrorRedirectBlocked
           message:@"redirect does not point to an HTTPS URL without credentials"];
    } else if (self.formOrigin != nil && ![request.HTTPMethod isEqualToString:@"GET"] &&
               !SharesHTTPSOrigin(request.URL, self.formOrigin)) {
        [self fail:RustwebErrorBlocked message:@"form redirect would send the request body to another origin"];
    } else if (self.origin != nil && !AllowsSubresourceTarget(request.URL, self.origin)) {
        [self fail:RustwebErrorBlocked
           message:[NSString stringWithFormat:@"%@ redirect must not lead to a private network address",
                                              self.subresourceName]];
    } else if (self.fixtureRoot != nil && !IsLoopbackHost(request.URL.host)) {
        [self fail:RustwebErrorRedirectBlocked message:@"fixture requests may only redirect to a loopback host"];
    } else if (self.redirects >= maxRedirects) {
        [self fail:RustwebErrorTooManyRedirects message:@"too many redirects"];
    } else {
        self.redirects += 1;
    }

    // Validators sent to the first URL are not for the redirect target.
    self.cached = nil;
    NSURLRequest *next = request;
    if (self.failure == nil) {
        NSMutableURLRequest *clean = [request mutableCopy];
        [clean setValue:nil forHTTPHeaderField:@"If-None-Match"];
        [clean setValue:nil forHTTPHeaderField:@"If-Modified-Since"];
        // Cookies are decided per hop: the redirecting response may set some, and the next URL may
        // be another site that must not receive this one's.
        if ([self keepsCookies]) {
            [self storeCookiesFromResponse:response];
            if (self.initiator.length != 0 && self.cookieSameSite != NULL) {
                NSData *from = [self.initiator dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
                NSData *to = [request.URL.absoluteString dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
                if (!self.cookieSameSite(from.bytes, from.length, to.bytes, to.length)) {
                    self.chainCrossSite = YES;
                }
            }
            [clean setValue:[self cookieHeaderForURL:request.URL method:request.HTTPMethod]
                forHTTPHeaderField:@"Cookie"];
        }
        next = clean;
    }
    completionHandler(self.failure == nil ? next : nil);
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
    if (http != nil && http.statusCode == 304 && self.cached != nil && self.redirects == 0 &&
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
        [self storeCookiesFromResponse:http];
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
    NSUInteger limit = self.bodyLimit;
    if (data.length > limit - self.body.length) {
        [self fail:RustwebErrorTooLarge message:self.bodyLimitError];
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

    if (self.failure == nil && self.cacheable && self.cacheState == RustwebCacheNetwork && self.redirects == 0 &&
        [CacheKey(self.response.URL, self.fixtureRoot != nil) isEqualToString:self.cacheKey]) {
        RustwebCacheEntry *entry = MakeCacheEntry(self.response, self.body);
        if (entry != nil) {
            CacheInsert(self.cacheKey, entry);
        }
    }

    dispatch_semaphore_signal(self.completed);
}

// Basic, Digest, NTLM, Negotiate (Kerberos) and client certificates would let any site use
// the user's identity. Decline them all, so the page sees its own 401 instead.
- (void)URLSession:(NSURLSession *)session
                   task:(NSURLSessionTask *)task
    didReceiveChallenge:(NSURLAuthenticationChallenge *)challenge
      completionHandler:(void (^)(NSURLSessionAuthChallengeDisposition, NSURLCredential *))completionHandler {
    if (![challenge.protectionSpace.authenticationMethod isEqualToString:NSURLAuthenticationMethodServerTrust]) {
        completionHandler(NSURLSessionAuthChallengeRejectProtectionSpace, nil);
        return;
    }
    [self URLSession:session didReceiveChallenge:challenge completionHandler:completionHandler];
}

- (void)URLSession:(NSURLSession *)session
     didReceiveChallenge:(NSURLAuthenticationChallenge *)challenge
       completionHandler:(void (^)(NSURLSessionAuthChallengeDisposition, NSURLCredential *))completionHandler {
    NSURLProtectionSpace *space = challenge.protectionSpace;
    if (![space.authenticationMethod isEqualToString:NSURLAuthenticationMethodServerTrust]) {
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

typedef NSDictionary<NSString *, NSArray<NSString *> *> CSPDirectives;

static NSArray<CSPDirectives *> *ParseCSPPolicies(NSString *policyHeader) {
    if (policyHeader == nil) return @[];

    NSCharacterSet *whitespace = [NSCharacterSet characterSetWithCharactersInString:@" \t"];
    NSCharacterSet *invalidName = [[NSCharacterSet characterSetWithCharactersInString:@"abcdefghijklmnopqrstuvwxyz0123456789-"] invertedSet];
    for (NSUInteger index = 0; index < policyHeader.length; index++) {
        unichar character = [policyHeader characterAtIndex:index];
        if (character != '\t' && (character < ' ' || character > '~')) {
            return nil;
        }
    }

    // Foundation combines repeated fields with commas. Each serialized policy applies.
    NSMutableArray<CSPDirectives *> *policies = [NSMutableArray array];
    for (NSString *policy in [policyHeader componentsSeparatedByString:@","]) {
        if ([policy stringByTrimmingCharactersInSet:whitespace].length == 0) {
            return nil;
        }

        NSMutableDictionary<NSString *, NSArray<NSString *> *> *directives = [NSMutableDictionary dictionary];
        for (NSString *directive in [policy componentsSeparatedByString:@";"]) {
            NSMutableArray<NSString *> *words = [NSMutableArray array];
            for (NSString *word in [directive componentsSeparatedByCharactersInSet:whitespace]) {
                if (word.length != 0) {
                    [words addObject:word.lowercaseString];
                }
            }
            NSString *name = words.firstObject;
            if (name == nil) {
                continue;
            }
            if ([name rangeOfCharacterFromSet:invalidName].location != NSNotFound) {
                return nil;
            }
            if (directives[name] == nil) {
                [words removeObjectAtIndex:0];
                directives[name] = words;
            }
        }
        [policies addObject:directives];
    }
    return policies;
}

static BOOL HasMalformedSourceQuotes(NSArray<NSString *> *sources) {
    for (NSString *source in sources) {
        NSArray<NSString *> *quotedParts = [source componentsSeparatedByString:@"'"];
        BOOL singleQuoted = quotedParts.count == 3 && [source hasPrefix:@"'"] && [source hasSuffix:@"'"];
        if ([source containsString:@"\""] || (quotedParts.count > 1 && !singleQuoted)) {
            return YES;
        }
    }
    return NO;
}

static BOOL RestrictsStyles(NSArray<CSPDirectives *> *policies) {
    if (!policies) return YES;
    for (CSPDirectives *directives in policies) {
        NSArray<NSString *> *sandbox = directives[@"sandbox"];
        if (sandbox != nil && ![sandbox containsObject:@"allow-same-origin"]) {
            return YES;
        }
        NSArray<NSString *> *sources = directives[@"style-src-elem"] ?: directives[@"style-src"] ?: directives[@"default-src"];
        if (sources != nil && (![sources containsObject:@"'self'"] || HasMalformedSourceQuotes(sources))) {
            return YES;
        }
    }
    return NO;
}

static BOOL RestrictsForms(NSArray<CSPDirectives *> *policies) {
    if (!policies) return YES;
    for (CSPDirectives *directives in policies) {
        NSArray<NSString *> *sandbox = directives[@"sandbox"];
        if (directives[@"form-action"] || (sandbox &&
            (![sandbox containsObject:@"allow-forms"] || ![sandbox containsObject:@"allow-same-origin"]))) return YES;
    }
    return NO;
}

// Whether scripts cannot run in the document at all. A script-src, default-src or Trusted Types
// policy does not disable scripts: the renderer receives the header text (RustwebFetchResponse.csp)
// and applies it script by script, so a nonce'd or same-origin script still runs and a violating
// one is blocked. A header that cannot be parsed, or a sandbox without allow-scripts and
// allow-same-origin, still disables every script, since the renderer could not enforce it.
static BOOL RestrictsScripts(NSArray<CSPDirectives *> *policies) {
    if (!policies) return YES;
    for (CSPDirectives *directives in policies) {
        NSArray<NSString *> *sandbox = directives[@"sandbox"];
        if (sandbox && (![sandbox containsObject:@"allow-scripts"] ||
                        ![sandbox containsObject:@"allow-same-origin"])) return YES;
    }
    return NO;
}

static BOOL RestrictsSockets(NSArray<CSPDirectives *> *policies) {
    if (!policies) return YES;
    for (CSPDirectives *directives in policies) {
        NSArray<NSString *> *sandbox = directives[@"sandbox"];
        if (sandbox != nil && ![sandbox containsObject:@"allow-same-origin"]) {
            return YES;
        }
        // The page socket loader independently enforces the document's HTTPS origin.
        NSArray<NSString *> *sources = directives[@"connect-src"] ?: directives[@"default-src"];
        if (sources != nil && (![sources containsObject:@"'self'"] || HasMalformedSourceQuotes(sources))) {
            return YES;
        }
    }
    return NO;
}

static void WriteResult(RustwebFetchResponse *out, RustwebFetchDelegate *delegate, NSString *failure,
                        uint8_t failureKind) {
    NSHTTPURLResponse *response = failure == nil ? delegate.response : nil;
    NSString *contentType = [response valueForHTTPHeaderField:@"Content-Type"] ?: response.MIMEType;
    NSData *urlData = [response.URL.absoluteString dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *typeData = [contentType dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *errorData = [failure dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *protocolData = [delegate.protocolName dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    // Only the enforced header: Content-Security-Policy-Report-Only is never read, so a report-only
    // policy cannot block anything. Foundation joins repeated fields with commas.
    NSString *policy = [response valueForHTTPHeaderField:@"Content-Security-Policy"];
    NSData *policyData = [policy dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *body = response == nil ? [NSData data] : [delegate.body copy];
    NSMutableString *headerLines = [NSMutableString string];
    if (delegate.apiRequest && response != nil) {
        for (id key in response.allHeaderFields) {
            NSString *name = [key description];
            NSString *value = [[response.allHeaderFields[key] description]
                stringByReplacingOccurrencesOfString:@"\n" withString:@" "];
            [headerLines appendFormat:@"%@: %@\n", name, [value stringByReplacingOccurrencesOfString:@"\r" withString:@" "]];
        }
    }
    NSData *headerData = [headerLines dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    BOOL hasTiming = response != nil && delegate.startedAt != 0 && delegate.headersAt >= delegate.startedAt;

    // Hold the backing bytes across the autorelease pool and until Rust copies them.
    out->owner = CFBridgingRetain(@[urlData, typeData, body, errorData, protocolData, policyData, headerData]);
    out->url = BytesForData(urlData);
    out->content_type = BytesForData(typeData);
    out->body = BytesForData(body);
    out->error = BytesForData(errorData);
    out->protocol = BytesForData(protocolData);
    out->csp = BytesForData(policyData);
    out->headers = BytesForData(headerData);
    out->error_kind = failure == nil ? 0 : (failureKind != 0 ? failureKind : RustwebErrorOther);
    out->cache_state = delegate.cacheState;
    out->status = (uint16_t)response.statusCode;
    NSArray<CSPDirectives *> *policies = ParseCSPPolicies(policy);
    out->restricts_scripts = RestrictsScripts(policies);
    out->restricts_styles = RestrictsStyles(policies);
    out->restricts_forms = RestrictsForms(policies);
    out->restricts_sockets = RestrictsSockets(policies);
    // AVKit handles redirects without checking the document's policy.
    out->restricts_media = policy != nil;
    out->has_headers_elapsed = hasTiming;
    out->headers_elapsed_nanos = hasTiming ? delegate.headersAt - delegate.startedAt : 0;
}

static void WriteFailure(RustwebFetchResponse *out, uint8_t kind, NSString *message) {
    WriteResult(out, nil, message, kind);
}

static NSURLSessionConfiguration *FetchConfiguration(void) {
    NSURLSessionConfiguration *configuration = [NSURLSessionConfiguration ephemeralSessionConfiguration];
    configuration.timeoutIntervalForRequest = idleTimeout;
    configuration.timeoutIntervalForResource = resourceTimeout;
    configuration.requestCachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
    configuration.URLCache = nil;
    // Foundation never stores or sends cookies. A browsing session keeps them in the Rust jar,
    // which applies Domain, Path, Secure, SameSite and third-party rules on every redirect hop;
    // a plain fetch keeps none at all.
    configuration.HTTPCookieStorage = nil;
    configuration.HTTPShouldSetCookies = NO;
    configuration.HTTPCookieAcceptPolicy = NSHTTPCookieAcceptPolicyNever;
    configuration.URLCredentialStorage = nil;
    configuration.waitsForConnectivity = NO;
    configuration.TLSMinimumSupportedProtocolVersion = tls_protocol_version_TLSv12;
    return configuration;
}

static NSURLSession *PooledFetchSession(void) {
    static NSURLSession *session;
    static dispatch_once_t initialize;
    dispatch_once(&initialize, ^{
        session = [NSURLSession sessionWithConfiguration:FetchConfiguration()];
    });
    return session;
}

@interface GustBrowserSession : NSObject
@property(nonatomic, strong) NSURLSession *session;
@property(nonatomic, strong) NSData *fixtureRoot;
@end

@implementation GustBrowserSession
- (void)dealloc {
    [_session invalidateAndCancel];
}
@end

// TEST ONLY. The packaged app trusts one extra DER root, for loopback hosts only, when it is
// launched with GUST_TEST_FIXTURE_ROOT (see app.m). That lets a script drive the real window against
// a local HTTPS fixture. It is read before the first load and never changes the system trust store.
// Release builds (GUST_TEST_HOOKS 0) never set it: the setter below does nothing and the loaders
// ignore any anchor a caller passes, so the extra trust cannot be enabled there.
static NSData *gTestFixtureRoot;

void gust_set_test_fixture_root(const uint8_t *der, size_t length) {
#if GUST_TEST_HOOKS
    gTestFixtureRoot = der != NULL && length != 0 ? [NSData dataWithBytes:der length:length] : nil;
#else
    (void)der;
    (void)length;
#endif
}

const void *gust_create_browser_session(RustwebBytes fixtureRoot) {
#if !GUST_TEST_HOOKS
    fixtureRoot.len = 0;
#endif
    @autoreleasepool {
        if (@available(macOS 12.0, *)) {
            GustBrowserSession *browser = [[GustBrowserSession alloc] init];
            RustwebFetchDelegate *trust = nil;
            if (fixtureRoot.len == 0 && gTestFixtureRoot != nil) {
                browser.fixtureRoot = gTestFixtureRoot;
                trust = [[RustwebFetchDelegate alloc] init];
                trust.fixtureRoot = browser.fixtureRoot;
            } else if (fixtureRoot.len != 0) {
                browser.fixtureRoot = [NSData dataWithBytes:fixtureRoot.data length:fixtureRoot.len];
                trust = [[RustwebFetchDelegate alloc] init];
                trust.fixtureRoot = browser.fixtureRoot;
            }
            browser.session = [NSURLSession sessionWithConfiguration:FetchConfiguration()
                                                           delegate:trust delegateQueue:nil];
            return CFBridgingRetain(browser);
        }
        return NULL;
    }
}

void gust_release_browser_session(const void *session) {
    CFRelease(session);
}

void rustweb_fetch(RustwebBytes rawURL, RustwebBytes rawDocumentURL, RustwebBytes fixtureRoot,
                   uint8_t loadsStylesheet, const void *browserHandle, RustwebBytes formBody,
                   uint8_t isFormPost, const RustwebOptions *options, RustwebFetchResponse *out) {
#if !GUST_TEST_HOOKS
    fixtureRoot.len = 0;
#endif
    @autoreleasepool {
        GustBrowserSession *browser = (__bridge GustBrowserSession *)browserHandle;
        NSURL *documentURL = nil;
        if (rawDocumentURL.len != 0 || loadsStylesheet) {
            documentURL = ParseURL(rawDocumentURL, nil);
            if (!IsHTTPSURL(documentURL)) {
                WriteFailure(out, RustwebErrorInvalidURL,
                             @"expected an absolute HTTPS document URL without credentials");
                return;
            }
        }

        NSURL *url = ParseURL(rawURL, documentURL);
        if (documentURL != nil && isFormPost && !SharesHTTPSOrigin(url, documentURL)) {
            WriteFailure(out, RustwebErrorBlocked,
                         @"form action URL must share the document's HTTPS origin without credentials");
            return;
        }
        if (documentURL != nil && !isFormPost && IsHTTPSURL(url) && !AllowsSubresourceTarget(url, documentURL)) {
            NSString *resource = loadsStylesheet ? @"stylesheet" : @"script";
            WriteFailure(out, RustwebErrorBlocked,
                         [NSString stringWithFormat:@"%@ URL must be an HTTPS location the page may load "
                                                     "(a public page may not load from a private network address)",
                                                    resource]);
            return;
        }
        if (!IsHTTPSURL(url)) {
            BOOL otherScheme = url.scheme.length != 0 && [url.scheme caseInsensitiveCompare:@"https"] != NSOrderedSame;
            WriteFailure(out, otherScheme ? RustwebErrorInsecureScheme : RustwebErrorInvalidURL,
                         @"expected an absolute HTTPS URL without credentials");
            return;
        }

        RustwebFetchDelegate *delegate = [RustwebFetchDelegate new];
        if (isFormPost) {
            if (!browser || !documentURL || formBody.len > 1024 * 1024) {
                WriteFailure(out, RustwebErrorTooLarge, @"form submission exceeds the browser transport limits");
                return;
            }
            delegate.formOrigin = documentURL;
        } else {
            delegate.origin = documentURL;
        }
        delegate.loadsStylesheet = loadsStylesheet != 0;
        if (browser != nil && options != NULL && options->cookie_jar != NULL) {
            delegate.cookieJar = options->cookie_jar;
            delegate.cookieHeader = options->cookie_header;
            delegate.cookieStore = options->cookie_store;
            delegate.cookieSameSite = options->cookie_same_site;
            delegate.documentString = documentURL.absoluteString;
            // A navigation is first party; a script, stylesheet or module belongs to its document.
            delegate.topLevel = documentURL == nil || isFormPost;
            if (options->initiator.len != 0) {
                delegate.initiator = [[NSString alloc] initWithBytes:options->initiator.data
                                                              length:options->initiator.len
                                                            encoding:NSUTF8StringEncoding];
            } else if (isFormPost) {
                delegate.initiator = documentURL.absoluteString;
            }
        }
        if (fixtureRoot.len != 0 || browser.fixtureRoot != nil) {
            if (!IsLoopbackHost(url.host)) {
                WriteFailure(out, RustwebErrorBlocked, @"fixture certificates are restricted to loopback hosts");
                return;
            }

            delegate.fixtureRoot = browser.fixtureRoot ?: [NSData dataWithBytes:fixtureRoot.data length:fixtureRoot.len];
        }
        delegate.completed = dispatch_semaphore_create(0);
        delegate.body = [NSMutableData data];
        delegate.cacheKey = CacheKey(url, delegate.fixtureRoot != nil);
        // Only plain GETs are stored. A form post may change what the server returns for its URL.
        delegate.cacheable = !isFormPost;
        if (isFormPost) {
            CacheRemove(delegate.cacheKey);
        }

        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
        request.mainDocumentURL = documentURL ?: url;
        request.cachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
        // Always set explicitly: the system default identifies as a networking library, and sites
        // treat that as a bot. The values come from the Rust caller so one place decides them.
        if (options != NULL) {
            NSString *agent = options->user_agent.len == 0 ? nil :
                [[NSString alloc] initWithBytes:options->user_agent.data length:options->user_agent.len
                                       encoding:NSUTF8StringEncoding];
            NSString *language = options->accept_language.len == 0 ? nil :
                [[NSString alloc] initWithBytes:options->accept_language.data length:options->accept_language.len
                                       encoding:NSUTF8StringEncoding];
            if (agent.length != 0) [request setValue:agent forHTTPHeaderField:@"User-Agent"];
            if (language.length != 0) [request setValue:language forHTTPHeaderField:@"Accept-Language"];
        }

        RustwebCacheEntry *entry = delegate.cacheable ? CacheLookup(delegate.cacheKey) : nil;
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

        BOOL subresource = documentURL != nil && !isFormPost;
        BOOL fixture = delegate.fixtureRoot != nil;
        request.timeoutInterval = fixture ? fixtureIdleTimeout : idleTimeout;
        NSTimeInterval budget = fixture ? fixtureDeadline : (subresource ? subresourceDeadline : resourceTimeout);

        NSURLSession *session = nil;
        NSURLSessionDataTask *task = nil;
        BOOL pooled = NO;
        if (isFormPost) {
            request.HTTPMethod = @"POST";
            request.HTTPBody = [NSData dataWithBytes:formBody.data length:formBody.len];
            [request setValue:@"application/x-www-form-urlencoded" forHTTPHeaderField:@"Content-Type"];
            NSURLComponents *origin = [NSURLComponents componentsWithURL:documentURL resolvingAgainstBaseURL:YES];
            origin.path = @"";
            origin.query = nil;
            origin.fragment = nil;
            if ([origin.port isEqualToNumber:@443]) origin.port = nil;
            [request setValue:origin.string forHTTPHeaderField:@"Origin"];
        }
        NSString *cookies = [delegate cookieHeaderForURL:url method:request.HTTPMethod];
        if (cookies.length != 0) [request setValue:cookies forHTTPHeaderField:@"Cookie"];
        if (@available(macOS 12.0, *)) {
            if (browser != nil || delegate.fixtureRoot == nil) {
                // The shared session reuses connections while the task owns all request state.
                pooled = YES;
                session = browser.session ?: PooledFetchSession();
                task = [session dataTaskWithRequest:request];
                task.delegate = delegate;
            }
        }
        if (!pooled) {
            // Fixture trust stays bound to its own session. Older systems require a session delegate.
            NSURLSessionConfiguration *configuration = FetchConfiguration();
            configuration.timeoutIntervalForRequest = request.timeoutInterval;
            configuration.timeoutIntervalForResource = budget;
            session = [NSURLSession sessionWithConfiguration:configuration delegate:delegate delegateQueue:nil];
            task = [session dataTaskWithRequest:request];
            if (@available(macOS 12.0, *)) {
                task.delegate = delegate;
            }
        }
        delegate.startedAt = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        [task resume];

        // The pooled sessions share one resource timeout, so each request carries its own budget.
        dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)((budget + 1) * NSEC_PER_SEC));
        if (dispatch_semaphore_wait(delegate.completed, deadline) != 0) {
            if (pooled) {
                [task cancel];
            } else {
                [session invalidateAndCancel];
            }
            WriteFailure(out, RustwebErrorTimeout, @"HTTPS request timed out");
            return;
        }

        if (!pooled) {
            [session finishTasksAndInvalidate];
        }
        WriteResult(out, delegate, delegate.failure, delegate.failureKind);
    }
}

// One HTTP exchange for the Rust fetch API (crates/gust-net/src/fetch.rs). It differs from
// rustweb_fetch in three ways: the method, headers and body are the caller's; redirects are not
// followed (the 3xx response is the result, so Rust can apply CORS and credential rules per hop);
// and the response carries every header. Cookies are sent and stored through the jar only when
// `useCookies` is set, and the jar itself withholds them from third-party requests.
void rustweb_request(RustwebBytes rawURL, RustwebBytes rawMethod, RustwebBytes rawHeaders,
                     RustwebBytes requestBody, RustwebBytes rawDocumentURL, RustwebBytes fixtureRoot,
                     uint8_t useCookies, const void *browserHandle, const RustwebOptions *options,
                     RustwebFetchResponse *out) {
#if !GUST_TEST_HOOKS
    fixtureRoot.len = 0;
#endif
    @autoreleasepool {
        GustBrowserSession *browser = (__bridge GustBrowserSession *)browserHandle;
        NSURL *documentURL = nil;
        if (rawDocumentURL.len != 0) {
            documentURL = ParseURL(rawDocumentURL, nil);
            if (!IsHTTPSURL(documentURL)) {
                WriteFailure(out, RustwebErrorInvalidURL, @"expected an absolute HTTPS document URL without credentials");
                return;
            }
        }
        NSURL *url = ParseURL(rawURL, nil);
        if (!IsHTTPSURL(url)) {
            BOOL otherScheme = url.scheme.length != 0 && [url.scheme caseInsensitiveCompare:@"https"] != NSOrderedSame;
            WriteFailure(out, otherScheme ? RustwebErrorInsecureScheme : RustwebErrorInvalidURL,
                         @"expected an absolute HTTPS URL without credentials");
            return;
        }
        if (documentURL != nil && !AllowsSubresourceTarget(url, documentURL)) {
            WriteFailure(out, RustwebErrorBlocked,
                         @"request URL must be an HTTPS location the page may load "
                          "(a public page may not load from a private network address)");
            return;
        }
        NSString *method = rawMethod.len == 0 ? @"GET" :
            [[NSString alloc] initWithBytes:rawMethod.data length:rawMethod.len encoding:NSUTF8StringEncoding];
        NSSet<NSString *> *methods = [NSSet setWithArray:@[@"GET", @"HEAD", @"POST", @"PUT", @"DELETE", @"PATCH", @"OPTIONS"]];
        if (![methods containsObject:method]) {
            WriteFailure(out, RustwebErrorBlocked, @"unsupported request method");
            return;
        }
        if (requestBody.len > 1024 * 1024 || rawHeaders.len > 64 * 1024) {
            WriteFailure(out, RustwebErrorTooLarge, @"request exceeds the browser transport limits");
            return;
        }

        RustwebFetchDelegate *delegate = [RustwebFetchDelegate new];
        delegate.apiRequest = YES;
        delegate.origin = documentURL;
        if (useCookies && browser != nil && options != NULL && options->cookie_jar != NULL) {
            delegate.cookieJar = options->cookie_jar;
            delegate.cookieHeader = options->cookie_header;
            delegate.cookieStore = options->cookie_store;
            delegate.cookieSameSite = options->cookie_same_site;
            delegate.documentString = documentURL.absoluteString;
            delegate.topLevel = documentURL == nil;
        }
        if (fixtureRoot.len != 0 || browser.fixtureRoot != nil) {
            if (!IsLoopbackHost(url.host)) {
                WriteFailure(out, RustwebErrorBlocked, @"fixture certificates are restricted to loopback hosts");
                return;
            }
            delegate.fixtureRoot = browser.fixtureRoot ?: [NSData dataWithBytes:fixtureRoot.data length:fixtureRoot.len];
        }
        delegate.completed = dispatch_semaphore_create(0);
        delegate.body = [NSMutableData data];
        delegate.cacheable = NO;

        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
        request.HTTPMethod = method;
        request.mainDocumentURL = documentURL ?: url;
        request.cachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
        if (options != NULL) {
            NSString *agent = options->user_agent.len == 0 ? nil :
                [[NSString alloc] initWithBytes:options->user_agent.data length:options->user_agent.len
                                       encoding:NSUTF8StringEncoding];
            NSString *language = options->accept_language.len == 0 ? nil :
                [[NSString alloc] initWithBytes:options->accept_language.data length:options->accept_language.len
                                       encoding:NSUTF8StringEncoding];
            if (agent.length != 0) [request setValue:agent forHTTPHeaderField:@"User-Agent"];
            if (language.length != 0) [request setValue:language forHTTPHeaderField:@"Accept-Language"];
        }
        NSString *headerText = rawHeaders.len == 0 ? @"" :
            [[NSString alloc] initWithBytes:rawHeaders.data length:rawHeaders.len encoding:NSUTF8StringEncoding];
        for (NSString *line in [headerText componentsSeparatedByString:@"\n"]) {
            NSRange colon = [line rangeOfString:@":"];
            if (colon.location == NSNotFound || colon.location == 0) continue;
            NSString *name = [line substringToIndex:colon.location];
            NSString *value = [[line substringFromIndex:colon.location + 1]
                stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
            // Cookies come from the jar alone, and the transport owns framing.
            NSString *lower = name.lowercaseString;
            if ([lower isEqualToString:@"cookie"] || [lower isEqualToString:@"host"] ||
                [lower isEqualToString:@"content-length"] || [lower isEqualToString:@"transfer-encoding"]) continue;
            [request setValue:value forHTTPHeaderField:name];
        }
        if (requestBody.len != 0) {
            request.HTTPBody = [NSData dataWithBytes:requestBody.data length:requestBody.len];
        }
        NSString *cookies = [delegate cookieHeaderForURL:url method:method];
        if (cookies.length != 0) [request setValue:cookies forHTTPHeaderField:@"Cookie"];

        BOOL fixture = delegate.fixtureRoot != nil;
        request.timeoutInterval = fixture ? fixtureIdleTimeout : idleTimeout;
        NSTimeInterval budget = fixture ? fixtureDeadline : subresourceDeadline;
        NSURLSession *session = nil;
        NSURLSessionDataTask *task = nil;
        BOOL pooled = NO;
        if (@available(macOS 12.0, *)) {
            if (browser != nil || delegate.fixtureRoot == nil) {
                pooled = YES;
                session = browser.session ?: PooledFetchSession();
                task = [session dataTaskWithRequest:request];
                task.delegate = delegate;
            }
        }
        if (!pooled) {
            NSURLSessionConfiguration *configuration = FetchConfiguration();
            configuration.timeoutIntervalForRequest = request.timeoutInterval;
            configuration.timeoutIntervalForResource = budget;
            session = [NSURLSession sessionWithConfiguration:configuration delegate:delegate delegateQueue:nil];
            task = [session dataTaskWithRequest:request];
            if (@available(macOS 12.0, *)) {
                task.delegate = delegate;
            }
        }
        delegate.startedAt = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        [task resume];
        dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)((budget + 1) * NSEC_PER_SEC));
        if (dispatch_semaphore_wait(delegate.completed, deadline) != 0) {
            if (pooled) {
                [task cancel];
            } else {
                [session invalidateAndCancel];
            }
            WriteFailure(out, RustwebErrorTimeout, @"HTTPS request timed out");
            return;
        }
        if (!pooled) {
            [session finishTasksAndInvalidate];
        }
        WriteResult(out, delegate, delegate.failure, delegate.failureKind);
    }
}

void rustweb_release_fetch_response(const void *owner) {
    CFRelease(owner);
}
