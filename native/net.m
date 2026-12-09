#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <dispatch/dispatch.h>
#include <stdint.h>
#include <time.h>

typedef struct {
    const uint8_t *data;
    size_t len;
} RustwebBytes;

typedef struct {
    const void *owner;
    RustwebBytes url;
    RustwebBytes content_type;
    RustwebBytes body;
    RustwebBytes error;
    uint64_t headers_elapsed_nanos;
    uint16_t status;
    uint8_t has_headers_elapsed;
    uint8_t restricts_scripts;
} RustwebFetchResponse;

static const NSUInteger maxBodyBytes = 32 * 1024 * 1024;
static const NSUInteger maxScriptBodyBytes = 256 * 1024;
static const NSUInteger maxRedirects = 10;
static const NSTimeInterval idleTimeout = 10;
static const NSTimeInterval resourceTimeout = 30;

static BOOL IsHTTPSURL(NSURL *url) {
    return url.scheme.length != 0 &&
           [url.scheme caseInsensitiveCompare:@"https"] == NSOrderedSame &&
           url.host.length != 0 && url.user == nil && url.password == nil;
}

static BOOL SharesHTTPSOrigin(NSURL *url, NSURL *origin) {
    if (!IsHTTPSURL(url) || !IsHTTPSURL(origin)) {
        return NO;
    }

    NSNumber *port = url.port ?: @443;
    NSNumber *originPort = origin.port ?: @443;
    if (port.integerValue < 1 || port.integerValue > UINT16_MAX || ![port isEqualToNumber:originPort]) {
        return NO;
    }

    NSURLComponents *components = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:YES];
    NSURLComponents *originComponents = [NSURLComponents componentsWithURL:origin resolvingAgainstBaseURL:YES];
    NSString *host = components.percentEncodedHost;
    NSString *originHost = originComponents.percentEncodedHost;
    return host.length != 0 && originHost.length != 0 &&
           [host caseInsensitiveCompare:originHost] == NSOrderedSame;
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

@interface RustwebFetchDelegate : NSObject <NSURLSessionDataDelegate>
@property(nonatomic, strong) dispatch_semaphore_t completed;
@property(nonatomic, strong) NSMutableData *body;
@property(nonatomic, strong) NSHTTPURLResponse *response;
@property(nonatomic, copy) NSString *failure;
@property(nonatomic, copy) NSData *fixtureRoot;
@property(nonatomic, strong) NSURL *scriptOrigin;
@property(nonatomic) NSUInteger redirects;
@property(nonatomic) uint64_t startedAt;
@property(nonatomic) uint64_t headersAt;
@end

@implementation RustwebFetchDelegate
- (void)URLSession:(NSURLSession *)session
                         task:(NSURLSessionTask *)task
   willPerformHTTPRedirection:(NSHTTPURLResponse *)response
                   newRequest:(NSURLRequest *)request
            completionHandler:(void (^)(NSURLRequest *))completionHandler {
    if (!IsHTTPSURL(request.URL)) {
        self.failure = @"redirect does not point to an HTTPS URL without credentials";
    } else if (self.scriptOrigin != nil && !SharesHTTPSOrigin(request.URL, self.scriptOrigin)) {
        self.failure = @"script redirect must stay on the document's HTTPS origin";
    } else if (self.fixtureRoot != nil && !IsLoopbackHost(request.URL.host)) {
        self.failure = @"fixture requests may only redirect to a loopback host";
    } else if (self.redirects >= maxRedirects) {
        self.failure = @"too many redirects";
    } else {
        self.redirects += 1;
    }

    completionHandler(self.failure == nil ? request : nil);
    if (self.failure != nil) {
        [task cancel];
    }
}

- (void)URLSession:(NSURLSession *)session
              dataTask:(NSURLSessionDataTask *)task
    didReceiveResponse:(NSURLResponse *)response
     completionHandler:(void (^)(NSURLSessionResponseDisposition))completionHandler {
    if (self.failure == nil && ![response isKindOfClass:[NSHTTPURLResponse class]]) {
        self.failure = @"the server did not return an HTTP response";
    }

    NSHTTPURLResponse *http = self.failure == nil ? (NSHTTPURLResponse *)response : nil;
    if (http != nil && self.scriptOrigin != nil) {
        if (!SharesHTTPSOrigin(http.URL, self.scriptOrigin)) {
            self.failure = @"script response did not come from the document's HTTPS origin";
        } else if (http.statusCode < 200 || http.statusCode >= 300) {
            self.failure = [NSString stringWithFormat:@"script returned HTTP %ld", (long)http.statusCode];
        } else if (!IsJavaScriptContentType([http valueForHTTPHeaderField:@"Content-Type"])) {
            self.failure = @"script response must have a JavaScript Content-Type";
        } else {
            NSString *encoding = [http valueForHTTPHeaderField:@"Content-Encoding"];
            BOOL identity = encoding.length == 0 || [encoding caseInsensitiveCompare:@"identity"] == NSOrderedSame;
            if (identity && http.expectedContentLength > (int64_t)maxScriptBodyBytes) {
                self.failure = @"script response body exceeds 256 KiB";
            }
        }
    } else if (http.expectedContentLength > (int64_t)maxBodyBytes) {
        self.failure = @"response body exceeds 32 MiB";
    }

    if (self.failure != nil) {
        completionHandler(NSURLSessionResponseCancel);
        return;
    }

    self.response = (NSHTTPURLResponse *)response;
    self.headersAt = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    completionHandler(NSURLSessionResponseAllow);
}

- (void)URLSession:(NSURLSession *)session
          dataTask:(NSURLSessionDataTask *)task
    didReceiveData:(NSData *)data {
    if (self.failure != nil) {
        return;
    }

    NSUInteger limit = self.scriptOrigin == nil ? maxBodyBytes : maxScriptBodyBytes;
    if (data.length > limit - self.body.length) {
        self.failure = self.scriptOrigin == nil ? @"response body exceeds 32 MiB" : @"script response body exceeds 256 KiB";
        [task cancel];
        return;
    }

    [self.body appendData:data];
}

- (void)URLSession:(NSURLSession *)session
                    task:(NSURLSessionTask *)task
    didCompleteWithError:(NSError *)error {
    if (self.failure == nil && error != nil) {
        self.failure = error.localizedDescription;
    }
    if (self.failure == nil && self.response == nil) {
        self.failure = @"the request ended before receiving an HTTP response";
    }

    dispatch_semaphore_signal(self.completed);
}

- (void)URLSession:(NSURLSession *)session
                  task:(NSURLSessionTask *)task
   didReceiveChallenge:(NSURLAuthenticationChallenge *)challenge
     completionHandler:(void (^)(NSURLSessionAuthChallengeDisposition, NSURLCredential *))completionHandler {
    NSURLProtectionSpace *space = challenge.protectionSpace;
    if (self.fixtureRoot == nil ||
        ![space.authenticationMethod isEqualToString:NSURLAuthenticationMethodServerTrust]) {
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

    self.failure = @"local HTTPS fixture failed certificate verification";
    completionHandler(NSURLSessionAuthChallengeCancelAuthenticationChallenge, nil);
}
@end

static NSURLSession *MakeSession(BOOL cached) {
    NSURLSessionConfiguration *configuration = [NSURLSessionConfiguration ephemeralSessionConfiguration];
    configuration.timeoutIntervalForRequest = idleTimeout;
    configuration.timeoutIntervalForResource = resourceTimeout;
    if (cached) {
        // Memory only and private to this process: nothing is written to disk. The system
        // cache honors Cache-Control (including no-store) and revalidates stale entries.
        // Requests carry no cookies or credentials, so entries are keyed by URL alone.
        configuration.requestCachePolicy = NSURLRequestUseProtocolCachePolicy;
        configuration.URLCache = [[NSURLCache alloc] initWithMemoryCapacity:48 * 1024 * 1024
                                                               diskCapacity:0
                                                                   directoryURL:nil];
    } else {
        configuration.requestCachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
        configuration.URLCache = nil;
    }
    configuration.HTTPCookieStorage = nil;
    configuration.HTTPShouldSetCookies = NO;
    configuration.URLCredentialStorage = nil;
    configuration.TLSMinimumSupportedProtocolVersion = tls_protocol_version_TLSv12;
    // A nil delegate queue gives the session a private serial queue. It can deliver
    // callbacks while either the command-line main thread or a worker waits in a fetch.
    return [NSURLSession sessionWithConfiguration:configuration delegate:nil delegateQueue:nil];
}

static NSURLSession *SharedSession(void) {
    static NSURLSession *session;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ session = MakeSession(YES); });
    return session;
}

static RustwebBytes BytesForData(NSData *data) {
    return (RustwebBytes){ .data = data.bytes, .len = data.length };
}

static void WriteResult(RustwebFetchResponse *out, RustwebFetchDelegate *delegate, NSString *failure) {
    NSHTTPURLResponse *response = failure == nil ? delegate.response : nil;
    NSString *contentType = [response valueForHTTPHeaderField:@"Content-Type"] ?: response.MIMEType;
    NSData *urlData = [response.URL.absoluteString dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *typeData = [contentType dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *errorData = [failure dataUsingEncoding:NSUTF8StringEncoding] ?: [NSData data];
    NSData *body = response == nil ? [NSData data] : delegate.body;
    BOOL hasTiming = response != nil && delegate.startedAt != 0 && delegate.headersAt >= delegate.startedAt;

    // Hold the backing bytes across the autorelease pool and until Rust copies them.
    out->owner = CFBridgingRetain(@[urlData, typeData, body, errorData]);
    out->url = BytesForData(urlData);
    out->content_type = BytesForData(typeData);
    out->body = BytesForData(body);
    out->error = BytesForData(errorData);
    out->status = (uint16_t)response.statusCode;
    out->restricts_scripts = [response valueForHTTPHeaderField:@"Content-Security-Policy"] != nil;
    out->has_headers_elapsed = hasTiming;
    out->headers_elapsed_nanos = hasTiming ? delegate.headersAt - delegate.startedAt : 0;
}

void rustweb_fetch(RustwebBytes rawURL, RustwebBytes rawDocumentURL, RustwebBytes fixtureRoot,
                   RustwebFetchResponse *out) {
    @autoreleasepool {
        NSURL *documentURL = nil;
        if (rawDocumentURL.len != 0) {
            documentURL = ParseURL(rawDocumentURL, nil);
            if (!IsHTTPSURL(documentURL)) {
                WriteResult(out, nil, @"expected an absolute HTTPS document URL without credentials");
                return;
            }
        }

        NSURL *url = ParseURL(rawURL, documentURL);
        if (documentURL != nil && !SharesHTTPSOrigin(url, documentURL)) {
            WriteResult(out, nil, @"script URL must share the document's HTTPS origin without credentials");
            return;
        }
        if (!IsHTTPSURL(url)) {
            WriteResult(out, nil, @"expected an absolute HTTPS URL without credentials");
            return;
        }

        RustwebFetchDelegate *delegate = [RustwebFetchDelegate new];
        delegate.scriptOrigin = documentURL;
        if (fixtureRoot.len != 0) {
            if (!IsLoopbackHost(url.host)) {
                WriteResult(out, nil, @"fixture certificates are restricted to loopback hosts");
                return;
            }

            delegate.fixtureRoot = [NSData dataWithBytes:fixtureRoot.data length:fixtureRoot.len];
        }
        delegate.completed = dispatch_semaphore_create(0);
        delegate.body = [NSMutableData data];

        // Requests without a fixture anchor share one session, so scripts and later pages
        // reuse the document's connection (HTTP/2 multiplexing) and its TLS session tickets.
        // A fixture request keeps a private session: a connection that was trusted through a
        // test anchor must never serve a request that has none.
        BOOL fixture = delegate.fixtureRoot != nil;
        NSURLSession *session = fixture ? MakeSession(NO) : SharedSession();
        NSURLSessionDataTask *task = [session dataTaskWithURL:url];
        // The task delegate keeps each request's limits, origin and trust anchor separate.
        task.delegate = delegate;
        delegate.startedAt = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        [task resume];

        dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)((resourceTimeout + 2) * NSEC_PER_SEC));
        if (dispatch_semaphore_wait(delegate.completed, deadline) != 0) {
            [task cancel];
            if (fixture) {
                [session invalidateAndCancel];
            }
            WriteResult(out, nil, @"HTTPS request timed out");
            return;
        }

        if (fixture) {
            [session finishTasksAndInvalidate];
        }
        WriteResult(out, delegate, delegate.failure);
    }
}

void rustweb_release_fetch_response(const void *owner) {
    CFRelease(owner);
}
