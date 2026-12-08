#import <Foundation/Foundation.h>
#import <QuartzCore/CAMetalLayer.h>

NS_ASSUME_NONNULL_BEGIN

typedef void (^GustMetalCompletion)(BOOL presented, CFTimeInterval presentedTime);

@interface GustMetalPresenter : NSObject

@property(nonatomic, readonly) CAMetalLayer *layer;

// AppKit attaches the layer to the view and keeps its frame equal to the view bounds.
- (nullable instancetype)init;

// Main thread only. The bytes must be immutable, top-down, tightly packed sRGB BGRA.
// YES transfers the request to the presenter and promises one asynchronous completion
// on the main thread. A zero time means the frame could not be presented.
- (BOOL)presentBGRA:(NSData *)bytes
              width:(NSUInteger)width
             height:(NSUInteger)height
              scale:(CGFloat)scale
         completion:(GustMetalCompletion)completion;

@end

NS_ASSUME_NONNULL_END
