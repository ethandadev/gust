#import "page-socket.h"
#import <Security/Security.h>
#import <Security/SecProtocolTypes.h>

static const NSUInteger MaxTextBytes = 64 * 1024;
static const NSUInteger MaxPendingMessages = 32;
static const NSUInteger MaxURLBytes = 8192;

typedef NS_ENUM(NSUInteger, GustPageSocketState) {
    GustPageSocketConnecting,
    GustPageSocketOpen,
    GustPageSocketClosing,
    GustPageSocketClosed,
};

@interface GustPageSocket () <NSURLSessionWebSocketDelegate>
@property NSURLSession *session;
@property NSURLSessionWebSocketTask *task;
@property(copy) void (^event)(NSUInteger, NSString *, NSUInteger, BOOL);
@property GustPageSocketState state;
@property NSMutableArray<NSString *> *pending;
@property BOOL sending;
@property BOOL receiving;
@property NSUInteger closeCode;
@property(copy) NSData *closeReason;
@property BOOL sentClose;
@end

// An escaped ASCII byte in a host (%6c, %00, %2f) could make two parsers disagree about
// which server a URL names. Escapes for non-ASCII bytes are ordinary IDN input.
static BOOL HasEscapedASCIIHost(NSURLComponents *parts) {
    NSString *raw = parts.percentEncodedHost;
    for (NSUInteger i = 0; i < raw.length; i++) {
        if ([raw characterAtIndex:i] != '%') continue;
        if (i + 2 >= raw.length) return YES;
        unsigned value = 0;
        NSScanner *scanner = [NSScanner scannerWithString:[raw substringWithRange:NSMakeRange(i + 1, 2)]];
        if (![scanner scanHexInt:&value] || value < 0x80) return YES;
    }
    return NO;
}

static NSUInteger EffectivePort(NSURLComponents *parts) {
    return parts.port != nil ? parts.port.unsignedIntegerValue : 443;
}

static NSURLComponents *SocketParts(NSURL *url, NSString *scheme) {
    NSString *urlString = url.absoluteString;
    if (urlString.length == 0 || [urlString lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > MaxURLBytes ||
        [urlString containsString:@"\\"] ||
        [urlString rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound ||
        [urlString rangeOfCharacterFromSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].location != NSNotFound) {
        return nil;
    }
    NSURLComponents *parts = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:YES];
    if (![parts.scheme.lowercaseString isEqualToString:scheme] || parts.host.length == 0 ||
        parts.user != nil || parts.password != nil || parts.fragment != nil ||
        (parts.port != nil && (parts.port.integerValue < 1 || parts.port.integerValue > UINT16_MAX)) ||
        HasEscapedASCIIHost(parts)) {
        return nil;
    }
    return parts;
}

@implementation GustPageSocket

- (instancetype)initWithURL:(NSURL *)url
                     origin:(NSString *)origin
                      event:(void (^)(NSUInteger, NSString *, NSUInteger, BOOL))event {
    self = [super init];
    if (self == nil) {
        return nil;
    }
    self.event = event;
    self.pending = [NSMutableArray array];
    NSURLComponents *endpoint = SocketParts(url, @"wss");
    NSURLComponents *documentOrigin = SocketParts([NSURL URLWithString:origin], @"https");
    __weak GustPageSocket *weakSelf = self;
    if (endpoint == nil || documentOrigin == nil || documentOrigin.query != nil ||
        (documentOrigin.path.length != 0 && ![documentOrigin.percentEncodedPath isEqualToString:@"/"])) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [weakSelf fail];
        });
        return self;
    }
    // The caller checks this too. Enforcing it here keeps a caller bug from opening a
    // socket to another origin.
    if ([endpoint.host caseInsensitiveCompare:documentOrigin.host] != NSOrderedSame ||
        EffectivePort(endpoint) != EffectivePort(documentOrigin)) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [weakSelf fail];
        });
        return self;
    }
    documentOrigin.scheme = @"https";
    documentOrigin.percentEncodedPath = @"";
    if ([documentOrigin.port isEqualToNumber:@443]) {
        documentOrigin.port = nil;
    }

    NSURLSessionConfiguration *config = NSURLSessionConfiguration.ephemeralSessionConfiguration;
    config.HTTPCookieStorage = nil;
    config.HTTPShouldSetCookies = NO;
    config.URLCache = nil;
    config.URLCredentialStorage = nil;
    config.requestCachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
    config.timeoutIntervalForRequest = 10;
    // TLS 1.0 and 1.1 are deprecated and downgradable.
    config.TLSMinimumSupportedProtocolVersion = tls_protocol_version_TLSv12;
    self.session = [NSURLSession sessionWithConfiguration:config delegate:self
                                           delegateQueue:NSOperationQueue.mainQueue];
    NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:endpoint.URL];
    request.HTTPShouldHandleCookies = NO;
    [request setValue:documentOrigin.string forHTTPHeaderField:@"Origin"];
    self.task = [self.session webSocketTaskWithRequest:request];
    self.task.maximumMessageSize = MaxTextBytes;
    [self.task resume];

    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        GustPageSocket *socket = weakSelf;
        if (socket != nil && socket.state == GustPageSocketConnecting) {
            [socket fail];
        }
    });
    return self;
}

- (void)sendText:(NSString *)text {
    if (self.state != GustPageSocketOpen) {
        return;
    }
    if ([text lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > MaxTextBytes ||
        self.pending.count >= MaxPendingMessages) {
        [self fail];
        return;
    }
    [self.pending addObject:[text copy]];
    [self sendNext];
}

- (void)sendNext {
    if (self.sending || self.state == GustPageSocketClosed) {
        return;
    }
    if (self.pending.count == 0) {
        if (self.state == GustPageSocketClosing && !self.sentClose) {
            self.sentClose = YES;
            [self.task cancelWithCloseCode:(NSURLSessionWebSocketCloseCode)self.closeCode
                                   reason:self.closeReason];
        }
        return;
    }
    self.sending = YES;
    NSURLSessionWebSocketMessage *message =
        [[NSURLSessionWebSocketMessage alloc] initWithString:self.pending.firstObject];
    __weak GustPageSocket *weakSelf = self;
    [self.task sendMessage:message completionHandler:^(NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            GustPageSocket *socket = weakSelf;
            if (socket == nil || socket.state == GustPageSocketClosed) {
                return;
            }
            if (error != nil) {
                [socket completeFromTask];
                return;
            }
            [socket.pending removeObjectAtIndex:0];
            socket.sending = NO;
            [socket sendNext];
        });
    }];
}

- (void)resumeMessages {
    if (self.state != GustPageSocketOpen || self.receiving) {
        return;
    }
    self.receiving = YES;
    __weak GustPageSocket *weakSelf = self;
    [self.task receiveMessageWithCompletionHandler:^(NSURLSessionWebSocketMessage *message, NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            GustPageSocket *socket = weakSelf;
            if (socket == nil || socket.state != GustPageSocketOpen) {
                return;
            }
            socket.receiving = NO;
            if (error != nil || message == nil) {
                [socket completeFromTask];
                return;
            }
            if (message.type != NSURLSessionWebSocketMessageTypeString || message.string == nil ||
                [message.string lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > MaxTextBytes) {
                [socket fail];
                return;
            }
            socket.event(1, message.string, 0, NO);
        });
    }];
}

- (void)closeWithCode:(NSUInteger)code reason:(NSString *)reason {
    if (self.state == GustPageSocketConnecting) {
        [self fail];
        return;
    }
    if (self.state != GustPageSocketOpen) {
        return;
    }
    NSData *bytes = [reason dataUsingEncoding:NSUTF8StringEncoding];
    if ((code != 1000 && (code < 3000 || code > 4999)) || bytes == nil || bytes.length > 123) {
        [self fail];
        return;
    }
    self.state = GustPageSocketClosing;
    self.closeCode = code;
    self.closeReason = bytes;
    [self sendNext];

    __weak GustPageSocket *weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        GustPageSocket *socket = weakSelf;
        if (socket != nil && socket.state == GustPageSocketClosing) {
            [socket completeFromTask];
        }
    });
}

- (void)cancel {
    self.state = GustPageSocketClosed;
    self.event = nil;
    [self.pending removeAllObjects];
    [self.session invalidateAndCancel];
    self.session = nil;
    self.task = nil;
}

- (void)fail {
    [self finishWithCode:1006 reason:nil clean:NO];
}

- (void)completeFromTask {
    if (self.state == GustPageSocketClosed) {
        return;
    }
    NSURLSessionWebSocketCloseCode code = self.task.closeCode;
    if (code == NSURLSessionWebSocketCloseCodeInvalid || code == NSURLSessionWebSocketCloseCodeAbnormalClosure ||
        (self.sentClose && code == (NSURLSessionWebSocketCloseCode)self.closeCode &&
         self.task.closeReason == nil)) {
        [self fail];
        return;
    }
    [self finishWithCode:code reason:self.task.closeReason clean:YES];
}

- (void)finishWithCode:(NSUInteger)code reason:(NSData *)reason clean:(BOOL)clean {
    void (^callback)(NSUInteger, NSString *, NSUInteger, BOOL) = self.event;
    [self cancel];
    if (callback == nil) {
        return;
    }
    NSString *text = reason == nil ? @"" : [[NSString alloc] initWithData:reason encoding:NSUTF8StringEncoding];
    if (!clean) {
        callback(2, @"", 0, NO);
    }
    callback(3, text ?: @"", code, clean);
}

- (void)URLSession:(NSURLSession *)session webSocketTask:(NSURLSessionWebSocketTask *)task
        didOpenWithProtocol:(NSString *)protocol {
    (void)session;
    (void)task;
    (void)protocol;
    if (self.state != GustPageSocketConnecting) {
        return;
    }
    self.state = GustPageSocketOpen;
    self.event(0, @"", 0, NO);
}

- (void)URLSession:(NSURLSession *)session webSocketTask:(NSURLSessionWebSocketTask *)task
        didCloseWithCode:(NSURLSessionWebSocketCloseCode)closeCode reason:(NSData *)reason {
    (void)session;
    (void)task;
    [self finishWithCode:closeCode reason:reason clean:YES];
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task
        didCompleteWithError:(NSError *)error {
    (void)session;
    (void)task;
    (void)error;
    [self completeFromTask];
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task
        willPerformHTTPRedirection:(NSHTTPURLResponse *)response newRequest:(NSURLRequest *)request
        completionHandler:(void (^)(NSURLRequest *))completionHandler {
    (void)session;
    (void)task;
    (void)response;
    (void)request;
    completionHandler(nil);
    [self fail];
}

- (void)URLSession:(NSURLSession *)session didReceiveChallenge:(NSURLAuthenticationChallenge *)challenge
        completionHandler:(void (^)(NSURLSessionAuthChallengeDisposition, NSURLCredential *))completionHandler {
    (void)session;
    BOOL isServerTrust =
        [challenge.protectionSpace.authenticationMethod isEqualToString:NSURLAuthenticationMethodServerTrust];
    completionHandler(isServerTrust ? NSURLSessionAuthChallengePerformDefaultHandling
                                    : NSURLSessionAuthChallengeCancelAuthenticationChallenge, nil);
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task
        didReceiveChallenge:(NSURLAuthenticationChallenge *)challenge
        completionHandler:(void (^)(NSURLSessionAuthChallengeDisposition, NSURLCredential *))completionHandler {
    (void)task;
    [self URLSession:session didReceiveChallenge:challenge completionHandler:completionHandler];
}

@end
