#import <AppKit/AppKit.h>

@class GustChromeView;
@protocol GustChromeViewDelegate <NSObject>
- (void)chromeView:(GustChromeView *)chromeView didSelectTabAtIndex:(NSUInteger)index;
- (void)chromeView:(GustChromeView *)chromeView didCloseTabAtIndex:(NSUInteger)index;
@end

@interface GustChromeView : NSView
@property(nonatomic, weak) id<GustChromeViewDelegate> delegate;
@property(nonatomic, readonly) NSTextField *addressField;
@property(nonatomic, readonly) NSButton *backButton;
@property(nonatomic, readonly) NSButton *forwardButton;
@property(nonatomic, readonly) NSButton *reloadButton;
@property(nonatomic, readonly) NSButton *bookmarkButton;
@property(nonatomic, readonly) NSButton *menuButton;
@property(nonatomic) BOOL secureConnection;
@property(nonatomic) BOOL bookmarked;
- (NSButton *)newTabButton __attribute__((objc_method_family(none)));
@property(nonatomic, readonly) NSButton *newTabButton;
- (void)setTabs:(NSArray<NSString *> *)titles activeIndex:(NSUInteger)activeIndex;
@end
