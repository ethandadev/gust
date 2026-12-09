#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <Security/SecProtocolTypes.h>
#import <dispatch/dispatch.h>
#import "test-hooks.h"
#include <arpa/inet.h>
#include <stdint.h>

typedef struct {
    const uint8_t *data;
    size_t len;
} GustSocketBytes;

typedef struct {
    const void *owner;
    GustSocketBytes bytes;
    uint16_t close_code;
    uint8_t kind;
} GustSocketResult;

enum {
    GustSocketError,
    GustSocketText,
    GustSocketBinary,
    GustSocketClosed,
    GustSocketSent,
};

static const NSUInteger messageLimit = 1024 * 1024;
static const int64_t handshakeTimeout = 10 * NSEC_PER_SEC;
static const int64_t operationTimeout = 30 * NSEC_PER_SEC;

static NSString *SocketString(GustSocketBytes bytes) {
    return [[NSString alloc] initWithBytes:bytes.data length:bytes.len encoding:NSUTF8StringEncoding];
}

static NSURLComponents *SocketURL(GustSocketBytes bytes, NSString *scheme) {
    if (bytes.len == 0 || bytes.len > 8192) {
        return nil;
    }
    NSString *input = SocketString(bytes);
    if (![[input lowercaseString] hasPrefix:[scheme stringByAppendingString:@"://"]] ||
        [input rangeOfString:@"\\"].location != NSNotFound ||
        [input rangeOfCharacterFromSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].location != NSNotFound ||
        [input rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound) {
        return nil;
    }
    NSString *authority = [[input substringFromIndex:scheme.length + 3]
        componentsSeparatedByCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@"/?#"]].firstObject;
    if ([authority hasSuffix:@":"]) {
        return nil;
    }
    NSURLComponents *components = [NSURLComponents componentsWithString:input];
    if (components.host.length == 0 || components.user != nil || components.password != nil ||
        components.fragment != nil || components.URL == nil ||
        (components.port != nil && (components.port.integerValue < 1 || components.port.integerValue > UINT16_MAX))) {
        return nil;
    }
    NSString *host = components.URL.host;
    if ([components.host hasPrefix:@"["] && [components.host hasSuffix:@"]"]) {
        NSString *address = [components.host substringWithRange:NSMakeRange(1, components.host.length - 2)];
        struct in6_addr parsed;
        if (inet_pton(AF_INET6, address.UTF8String, &parsed) != 1) {
            return nil;
        }
    } else {
        NSCharacterSet *asciiHost = [NSCharacterSet characterSetWithCharactersInString:
            @"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.-_"];
        if (host.length == 0 ||
            [host rangeOfCharacterFromSet:asciiHost.invertedSet].location != NSNotFound) {
            return nil;
        }
    }
    return components;
}

static NSString *SocketOrigin(GustSocketBytes bytes) {
    NSURLComponents *origin = SocketURL(bytes, @"https");
    if (origin == nil || (origin.path.length != 0 && ![origin.percentEncodedPath isEqualToString:@"/"]) ||
        origin.query != nil) {
        return nil;
    }
    origin.scheme = @"https";
    if ([origin.host hasPrefix:@"["]) {
        origin.host = origin.host.lowercaseString;
    } else {
        origin.host = origin.URL.host.lowercaseString;
    }
    origin.path = @"";
    if ([origin.port isEqualToNumber:@443]) {
        origin.port = nil;
    }
    return origin.string;
}

static void SocketResult(GustSocketResult *out, uint8_t kind, NSData *data) {
    out->owner = data == nil ? NULL : CFBridgingRetain(data);
    out->bytes = (GustSocketBytes){data.bytes, data.length};
    out->kind = kind;
}

static void SocketError(GustSocketResult *out, NSString *message) {
    SocketResult(out, GustSocketError, [message dataUsingEncoding:NSUTF8StringEncoding]);
}

@interface GustSocket : NSObject <NSURLSessionWebSocketDelegate>
@property(nonatomic) NSURLSession *session;
@property(nonatomic) NSURLSessionWebSocketTask *task;
@property(nonatomic) dispatch_semaphore_t handshake;
@property(nonatomic) NSString *handshakeError;
@property(nonatomic) BOOL opened;
@property(nonatomic) NSData *fixtureRoot;
- (void)abort;
- (void)close;
@end

@implementation GustSocket
- (void)abort {
    [self.session invalidateAndCancel];
}

- (void)close {
    [self.task cancelWithCloseCode:NSURLSessionWebSocketCloseCodeNormalClosure reason:nil];
    [self.session finishTasksAndInvalidate];
}

- (void)URLSession:(NSURLSession *)session
     webSocketTask:(NSURLSessionWebSocketTask *)task
 didOpenWithProtocol:(NSString *)protocol {
    (void)session;
    (void)task;
    (void)protocol;
    @synchronized (self) {
        self.opened = YES;
    }
    dispatch_semaphore_signal(self.handshake);
}

- (void)URLSession:(NSURLSession *)session
              task:(NSURLSessionTask *)task
didCompleteWithError:(NSError *)error {
    (void)session;
    (void)task;
    @synchronized (self) {
        self.handshakeError = error.localizedDescription ?: @"WebSocket handshake closed";
    }
    dispatch_semaphore_signal(self.handshake);
}

- (void)URLSession:(NSURLSession *)session
              task:(NSURLSessionTask *)task
willPerformHTTPRedirection:(NSHTTPURLResponse *)response
        newRequest:(NSURLRequest *)request
 completionHandler:(void (^)(NSURLRequest *))completionHandler {
    (void)session;
    (void)task;
    (void)response;
    (void)request;
    completionHandler(nil);
}

- (void)URLSession:(NSURLSession *)session
 didReceiveChallenge:(NSURLAuthenticationChallenge *)challenge
   completionHandler:(void (^)(NSURLSessionAuthChallengeDisposition, NSURLCredential *))completionHandler {
    (void)session;
    if (![challenge.protectionSpace.authenticationMethod isEqualToString:NSURLAuthenticationMethodServerTrust]) {
        completionHandler(NSURLSessionAuthChallengeCancelAuthenticationChallenge, nil);
        return;
    }
    if (self.fixtureRoot == nil) {
        completionHandler(NSURLSessionAuthChallengePerformDefaultHandling, nil);
        return;
    }

    SecTrustRef trust = challenge.protectionSpace.serverTrust;
    SecCertificateRef root = SecCertificateCreateWithData(NULL, (__bridge CFDataRef)self.fixtureRoot);
    BOOL trusted = NO;
    if (trust != NULL && root != NULL) {
        NSArray *anchors = @[(__bridge id)root];
        trusted = SecTrustSetAnchorCertificates(trust, (__bridge CFArrayRef)anchors) == errSecSuccess &&
                  SecTrustSetAnchorCertificatesOnly(trust, YES) == errSecSuccess &&
                  SecTrustEvaluateWithError(trust, NULL);
    }
    if (root != NULL) {
        CFRelease(root);
    }
    completionHandler(trusted ? NSURLSessionAuthChallengeUseCredential
                              : NSURLSessionAuthChallengeCancelAuthenticationChallenge,
                      trusted ? [NSURLCredential credentialForTrust:trust] : nil);
}
@end

const void *gust_socket_connect(GustSocketBytes endpoint, GustSocketBytes documentOrigin,
                                GustSocketBytes fixtureRoot, GustSocketResult *out) {
#if !GUST_TEST_HOOKS
    // Release builds never accept a caller-supplied trust anchor.
    fixtureRoot.len = 0;
#endif
    @autoreleasepool {
        NSURLComponents *url = SocketURL(endpoint, @"wss");
        if (url == nil) {
            SocketError(out, @"Expected an absolute WSS URL without credentials or a fragment");
            return NULL;
        }
        NSString *origin = SocketOrigin(documentOrigin);
        if (origin == nil) {
            SocketError(out, @"Expected an HTTPS document origin");
            return NULL;
        }
        GustSocket *socket = [GustSocket new];
        if (fixtureRoot.len != 0) {
            if (![url.host.lowercaseString isEqualToString:@"localhost"]) {
                SocketError(out, @"Fixture trust requires the localhost host name");
                return NULL;
            }
            socket.fixtureRoot = [NSData dataWithBytes:fixtureRoot.data length:fixtureRoot.len];
        }
        socket.handshake = dispatch_semaphore_create(0);
        NSURLSessionConfiguration *config = NSURLSessionConfiguration.ephemeralSessionConfiguration;
        config.HTTPCookieStorage = nil;
        config.HTTPShouldSetCookies = NO;
        config.URLCache = nil;
        config.URLCredentialStorage = nil;
        config.timeoutIntervalForRequest = 10;
        // TLS 1.0 and 1.1 are deprecated and downgradable.
        config.TLSMinimumSupportedProtocolVersion = tls_protocol_version_TLSv12;
        socket.session = [NSURLSession sessionWithConfiguration:config delegate:socket delegateQueue:nil];
        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url.URL];
        request.HTTPShouldHandleCookies = NO;
        [request setValue:origin forHTTPHeaderField:@"Origin"];
        socket.task = [socket.session webSocketTaskWithRequest:request];
        socket.task.maximumMessageSize = messageLimit;
        [socket.task resume];
        if (dispatch_semaphore_wait(socket.handshake, dispatch_time(DISPATCH_TIME_NOW, handshakeTimeout)) != 0) {
            SocketError(out, @"WebSocket handshake timed out");
        } else {
            @synchronized (socket) {
                if (socket.opened) {
                    return CFBridgingRetain(socket);
                }
                SocketError(out, socket.handshakeError ?: @"WebSocket handshake failed");
            }
        }
        [socket abort];
        return NULL;
    }
}

void gust_socket_send(const void *handle, uint8_t kind, GustSocketBytes bytes, GustSocketResult *out) {
    @autoreleasepool {
        GustSocket *socket = (__bridge GustSocket *)handle;
        if (bytes.len > messageLimit) {
            SocketError(out, @"WebSocket message exceeds 1 MiB");
            return;
        }
        NSURLSessionWebSocketMessage *message = kind == GustSocketText
            ? [[NSURLSessionWebSocketMessage alloc] initWithString:SocketString(bytes)]
            : [[NSURLSessionWebSocketMessage alloc] initWithData:[NSData dataWithBytes:bytes.data length:bytes.len]];
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block NSError *error;
        [socket.task sendMessage:message completionHandler:^(NSError *failure) {
            error = failure;
            dispatch_semaphore_signal(done);
        }];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, operationTimeout)) != 0) {
            SocketError(out, @"WebSocket send timed out");
        } else if (error != nil) {
            SocketError(out, error.localizedDescription);
        } else {
            SocketResult(out, GustSocketSent, nil);
        }
    }
}

void gust_socket_receive(const void *handle, GustSocketResult *out) {
    @autoreleasepool {
        GustSocket *socket = (__bridge GustSocket *)handle;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block NSURLSessionWebSocketMessage *message;
        __block NSError *error;
        [socket.task receiveMessageWithCompletionHandler:^(NSURLSessionWebSocketMessage *received, NSError *failure) {
            message = received;
            error = failure;
            dispatch_semaphore_signal(done);
        }];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, operationTimeout)) != 0) {
            SocketError(out, @"WebSocket receive timed out");
        } else if (message != nil) {
            BOOL text = message.type == NSURLSessionWebSocketMessageTypeString;
            NSData *bytes = text ? [message.string dataUsingEncoding:NSUTF8StringEncoding] : message.data;
            if (bytes == nil || bytes.length > messageLimit) {
                SocketError(out, @"Invalid or oversized WebSocket message");
            } else {
                SocketResult(out, text ? GustSocketText : GustSocketBinary, bytes);
            }
        } else if (socket.task.closeCode != NSURLSessionWebSocketCloseCodeInvalid) {
            SocketResult(out, GustSocketClosed, nil);
            out->close_code = (uint16_t)socket.task.closeCode;
        } else {
            SocketError(out, error.localizedDescription ?: @"WebSocket receive failed");
        }
    }
}

void gust_socket_release(const void *handle, uint8_t graceful) {
    @autoreleasepool {
        GustSocket *socket = CFBridgingRelease(handle);
        if (graceful) {
            [socket close];
        } else {
            [socket abort];
        }
    }
}

void gust_socket_release_data(const void *owner) {
    CFRelease(owner);
}
