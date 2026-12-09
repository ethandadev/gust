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
    uint8_t restricts_styles;
    uint8_t restricts_forms;
    uint8_t restricts_sockets;
    uint8_t restricts_media;
} RustwebFetchResponse;

static const NSUInteger maxBodyBytes = 32 * 1024 * 1024;
static const NSUInteger maxSubresourceBodyBytes = 256 * 1024;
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
@property(nonatomic, strong) NSURL *origin;
@property(nonatomic, strong) NSURL *formOrigin;
@property(nonatomic) BOOL loadsStylesheet;
@property(nonatomic) NSUInteger redirects;
@property(nonatomic) uint64_t startedAt;
@property(nonatomic) uint64_t headersAt;
@end

@implementation RustwebFetchDelegate
- (NSString *)subresourceName {
    return self.loadsStylesheet ? @"stylesheet" : @"script";
}

- (NSString *)bodyLimitError {
    return self.origin == nil ? @"response body exceeds 32 MiB" :
        [NSString stringWithFormat:@"%@ response body exceeds 256 KiB", self.subresourceName];
}

- (void)URLSession:(NSURLSession *)session
                         task:(NSURLSessionTask *)task
   willPerformHTTPRedirection:(NSHTTPURLResponse *)response
                   newRequest:(NSURLRequest *)request
            completionHandler:(void (^)(NSURLRequest *))completionHandler {
    if (!IsHTTPSURL(request.URL)) {
        self.failure = @"redirect does not point to an HTTPS URL without credentials";
    } else if (self.formOrigin != nil && ![request.HTTPMethod isEqualToString:@"GET"] &&
               !SharesHTTPSOrigin(request.URL, self.formOrigin)) {
        self.failure = @"form redirect would send the request body to another origin";
    } else if (self.origin != nil && !SharesHTTPSOrigin(request.URL, self.origin)) {
        self.failure = [NSString stringWithFormat:@"%@ redirect must stay on the document's HTTPS origin", self.subresourceName];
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
    if (http != nil && self.origin != nil) {
        NSString *essence = ContentTypeEssence([http valueForHTTPHeaderField:@"Content-Type"]);
        BOOL validType = self.loadsStylesheet ? [essence isEqualToString:@"text/css"] : IsJavaScriptContentType(essence);
        if (!SharesHTTPSOrigin(http.URL, self.origin)) {
            self.failure = [NSString stringWithFormat:@"%@ response did not come from the document's HTTPS origin", self.subresourceName];
        } else if (http.statusCode < 200 || http.statusCode >= 300) {
            self.failure = [NSString stringWithFormat:@"%@ returned HTTP %ld", self.subresourceName, (long)http.statusCode];
        } else if (!validType) {
            self.failure = self.loadsStylesheet ? @"stylesheet response must have a text/css Content-Type" :
                @"script response must have a JavaScript Content-Type";
        } else {
            NSString *encoding = [http valueForHTTPHeaderField:@"Content-Encoding"];
            BOOL identity = encoding.length == 0 || [encoding caseInsensitiveCompare:@"identity"] == NSOrderedSame;
            if (identity && http.expectedContentLength > (int64_t)maxSubresourceBodyBytes) {
                self.failure = self.bodyLimitError;
            }
        }
    } else if (http.expectedContentLength > (int64_t)maxBodyBytes) {
        self.failure = self.bodyLimitError;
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

    NSUInteger limit = self.origin == nil ? maxBodyBytes : maxSubresourceBodyBytes;
    if (data.length > limit - self.body.length) {
        self.failure = self.bodyLimitError;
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

static BOOL RestrictsScripts(NSArray<CSPDirectives *> *policies) {
    if (!policies) return YES;
    for (CSPDirectives *directives in policies) {
        NSArray<NSString *> *sandbox = directives[@"sandbox"];
        if (directives[@"script-src-elem"] || directives[@"script-src"] ||
            directives[@"default-src"] || directives[@"require-trusted-types-for"] ||
            (sandbox && (![sandbox containsObject:@"allow-scripts"] ||
                         ![sandbox containsObject:@"allow-same-origin"]))) return YES;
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
    NSString *policy = [response valueForHTTPHeaderField:@"Content-Security-Policy"];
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

static NSURLSessionConfiguration *FetchConfiguration(BOOL browsing) {
    NSURLSessionConfiguration *configuration = [NSURLSessionConfiguration ephemeralSessionConfiguration];
    configuration.timeoutIntervalForRequest = idleTimeout;
    configuration.timeoutIntervalForResource = resourceTimeout;
    configuration.requestCachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
    configuration.URLCache = nil;
    if (browsing) {
        configuration.HTTPCookieAcceptPolicy = NSHTTPCookieAcceptPolicyOnlyFromMainDocumentDomain;
    } else {
        configuration.HTTPCookieStorage = nil;
        configuration.HTTPShouldSetCookies = NO;
    }
    configuration.URLCredentialStorage = nil;
    return configuration;
}

static NSURLSession *PooledFetchSession(void) {
    static NSURLSession *session;
    static dispatch_once_t initialize;
    dispatch_once(&initialize, ^{
        session = [NSURLSession sessionWithConfiguration:FetchConfiguration(NO)];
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

const void *gust_create_browser_session(RustwebBytes fixtureRoot) {
    @autoreleasepool {
        if (@available(macOS 12.0, *)) {
            GustBrowserSession *browser = [[GustBrowserSession alloc] init];
            RustwebFetchDelegate *trust = nil;
            if (fixtureRoot.len != 0) {
                browser.fixtureRoot = [NSData dataWithBytes:fixtureRoot.data length:fixtureRoot.len];
                trust = [[RustwebFetchDelegate alloc] init];
                trust.fixtureRoot = browser.fixtureRoot;
            }
            browser.session = [NSURLSession sessionWithConfiguration:FetchConfiguration(YES)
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
                   uint8_t isFormPost, RustwebFetchResponse *out) {
    @autoreleasepool {
        GustBrowserSession *browser = (__bridge GustBrowserSession *)browserHandle;
        NSURL *documentURL = nil;
        if (rawDocumentURL.len != 0 || loadsStylesheet) {
            documentURL = ParseURL(rawDocumentURL, nil);
            if (!IsHTTPSURL(documentURL)) {
                WriteResult(out, nil, @"expected an absolute HTTPS document URL without credentials");
                return;
            }
        }

        NSURL *url = ParseURL(rawURL, documentURL);
        if (documentURL != nil && !SharesHTTPSOrigin(url, documentURL)) {
            NSString *resource = isFormPost ? @"form action" : loadsStylesheet ? @"stylesheet" : @"script";
            WriteResult(out, nil, [NSString stringWithFormat:@"%@ URL must share the document's HTTPS origin without credentials", resource]);
            return;
        }
        if (!IsHTTPSURL(url)) {
            WriteResult(out, nil, @"expected an absolute HTTPS URL without credentials");
            return;
        }

        RustwebFetchDelegate *delegate = [RustwebFetchDelegate new];
        if (isFormPost) {
            if (!browser || !documentURL || formBody.len > 1024 * 1024) {
                WriteResult(out, nil, @"form submission exceeds the browser transport limits");
                return;
            }
            delegate.formOrigin = documentURL;
        } else {
            delegate.origin = documentURL;
        }
        delegate.loadsStylesheet = loadsStylesheet != 0;
        if (fixtureRoot.len != 0 || browser.fixtureRoot != nil) {
            if (!IsLoopbackHost(url.host)) {
                WriteResult(out, nil, @"fixture certificates are restricted to loopback hosts");
                return;
            }

            delegate.fixtureRoot = browser.fixtureRoot ?: [NSData dataWithBytes:fixtureRoot.data length:fixtureRoot.len];
        }
        delegate.completed = dispatch_semaphore_create(0);
        delegate.body = [NSMutableData data];

        NSURLSession *session = nil;
        NSURLSessionDataTask *task = nil;
        BOOL pooled = NO;
        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
        request.mainDocumentURL = documentURL ?: url;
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
            session = [NSURLSession sessionWithConfiguration:FetchConfiguration(NO) delegate:delegate delegateQueue:nil];
            task = [session dataTaskWithRequest:request];
            if (@available(macOS 12.0, *)) {
                task.delegate = delegate;
            }
        }
        delegate.startedAt = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        [task resume];

        dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)((resourceTimeout + 2) * NSEC_PER_SEC));
        if (dispatch_semaphore_wait(delegate.completed, deadline) != 0) {
            if (pooled) {
                [task cancel];
            } else {
                [session invalidateAndCancel];
            }
            WriteResult(out, nil, @"HTTPS request timed out");
            return;
        }

        if (!pooled) {
            [session finishTasksAndInvalidate];
        }
        WriteResult(out, delegate, delegate.failure);
    }
}

void rustweb_release_fetch_response(const void *owner) {
    CFRelease(owner);
}
