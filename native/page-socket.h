#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

// Browser-owned WebSocket. Initialize and call on the main thread.
// Event kinds: 0 open, 1 text message, 2 error, 3 close.
@interface GustPageSocket : NSObject
- (instancetype)initWithURL:(NSURL *)url
                     origin:(NSString *)origin
                      event:(void (^)(NSUInteger kind, NSString *text, NSUInteger code, BOOL clean))event;
- (void)sendText:(NSString *)text;
// Request the next message after the previous event reaches the renderer.
- (void)resumeMessages;
- (void)closeWithCode:(NSUInteger)code reason:(NSString *)reason;
- (void)cancel;
@end

NS_ASSUME_NONNULL_END
