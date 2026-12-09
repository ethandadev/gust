#import <AppKit/AppKit.h>

// Browser window chrome: tab strip, navigation toolbar, address pill and
// downloads button.
//
// The owner keeps one GustChromeTabItem per tab and passes the ordered list to
// -setTabItems:activeIndex:. The chrome diffs by object identity, so adding,
// removing, reordering and selecting tabs animate instead of rebuilding.

typedef NS_ENUM(NSInteger, GustAddressStatus) {
    GustAddressStatusEmpty,    // New tab, nothing loaded
    GustAddressStatusLoading,  // Request in flight
    GustAddressStatusSecure,   // Loaded over HTTPS
    GustAddressStatusFailed,   // Load failed
};

typedef NS_ENUM(NSInteger, GustTabAction) {
    GustTabActionDuplicate,
    GustTabActionCloseOthers,
    GustTabActionCloseToRight,
};

@interface GustChromeTabItem : NSObject
@property(nonatomic, copy) NSString *title;      // Page title, empty until the page provides one
@property(nonatomic, copy) NSString *URLString;  // Current or pending address, empty for a new tab
@property(nonatomic) BOOL loading;
@property(nonatomic) BOOL failed;
@end

#pragma mark - Custom text input

// A text field drawn by Gust instead of AppKit: vertically centered text,
// styled placeholder, accent selection and caret through a custom field
// editor, and no bezel or system focus ring. Embed it in a GustPillField for
// the rounded, animated container.
@interface GustTextField : NSTextField
// Called when the field gains or loses keyboard focus.
@property(nonatomic, copy) void (^focusHandler)(BOOL focused);
// When set, the field shows the host of a URL in full color and the rest dimmed
// while it is not being edited.
@property(nonatomic) BOOL dimsURLPath;
// The last value set from code. Escape in the field restores it.
@property(nonatomic, readonly, copy) NSString *committedValue;
- (void)revertToCommittedValue;
@end

// Rounded pill container for a GustTextField, with hover, animated focus fill
// and an accent focus ring. Use -leftInset/-rightInset to reserve room for
// accessory views the owner adds on top.
@interface GustPillField : NSView
@property(nonatomic, readonly) GustTextField *textField;
@property(nonatomic) CGFloat leftInset;
@property(nonatomic) CGFloat rightInset;
@property(nonatomic, readonly) BOOL focused;
@property(nonatomic, copy) NSString *placeholder;
@end

// The overlay editor shown on top of a web page's text or password input. It
// is transparent and borderless, with 16px system text and 8px side padding to
// line up with the page-painted control, accent caret and selection, and an
// accent focus ring that fades in. Always rendered in the light appearance
// because page controls are painted white. Size it to the control's rect.
NSTextField *GustMakePageFieldEditor(BOOL password);

#pragma mark - Downloads

// What the toolbar's downloads UI shows about one download. The backend owns the real state
// (platform/macos/net/downloads.h); the app mirrors each of its events into one of these.
typedef NS_ENUM(NSInteger, GustDownloadEntryState) {
    GustDownloadEntryStateInProgress,
    GustDownloadEntryStateCompleted,
    GustDownloadEntryStateFailed,
    GustDownloadEntryStateCancelled,
    GustDownloadEntryStatePaused,
    GustDownloadEntryStateQueued,  // Waiting for a free transfer slot
};

@interface GustDownloadEntry : NSObject
@property(nonatomic, copy) NSString *identifier;   // Unique and stable for the download's life
@property(nonatomic, copy) NSString *filename;
@property(nonatomic, copy) NSURL *sourceURL;
@property(nonatomic, copy) NSURL *fileURL;         // Destination, once known
@property(nonatomic) int64_t bytesReceived;
@property(nonatomic) int64_t bytesTotal;           // Negative when the size is unknown
@property(nonatomic) double bytesPerSecond;        // 0 when unknown or stalled
@property(nonatomic) double etaSeconds;            // Negative when unknown
@property(nonatomic) BOOL dangerous;               // Executable-like: warn before opening
@property(nonatomic) GustDownloadEntryState state;
@property(nonatomic, copy) NSString *errorMessage;
@end

@class GustDownloadsController;
@protocol GustDownloadsControllerDelegate <NSObject>
@optional
- (void)downloadsController:(GustDownloadsController *)controller didRequestCancel:(GustDownloadEntry *)item;
- (void)downloadsController:(GustDownloadsController *)controller didRequestRetry:(GustDownloadEntry *)item;
- (void)downloadsController:(GustDownloadsController *)controller didRequestOpen:(GustDownloadEntry *)item;
- (void)downloadsController:(GustDownloadsController *)controller didRequestReveal:(GustDownloadEntry *)item;
- (void)downloadsController:(GustDownloadsController *)controller didRequestPause:(GustDownloadEntry *)item;
- (void)downloadsController:(GustDownloadsController *)controller didRequestResume:(GustDownloadEntry *)item;
// When the delegate implements these, the controller waits for the backend to report the
// removal (-removeDownload: / -clearFinished) instead of dropping rows by itself.
- (void)downloadsController:(GustDownloadsController *)controller didRequestRemove:(GustDownloadEntry *)item;
- (void)downloadsControllerDidRequestClearFinished:(GustDownloadsController *)controller;
@end

// Model behind the toolbar's downloads button and popover. The backend calls
// the mutating methods on the main thread; the UI observes the changes. The
// button stays hidden until the first download is added.
@interface GustDownloadsController : NSObject
@property(nonatomic, weak) id<GustDownloadsControllerDelegate> delegate;
@property(nonatomic, readonly, copy) NSArray<GustDownloadEntry *> *items;  // Newest first
@property(nonatomic) BOOL opensPanelWhenAdded;  // Default YES
@property(nonatomic) BOOL showsToasts;          // Completion and failure toasts. Default YES
- (GustDownloadEntry *)entryWithIdentifier:(NSString *)identifier;
- (void)addDownload:(GustDownloadEntry *)item;
// A negative total means the size is unknown (indeterminate progress).
- (void)updateDownload:(NSString *)identifier bytesReceived:(int64_t)received total:(int64_t)total;
- (void)updateDownload:(NSString *)identifier bytesReceived:(int64_t)received total:(int64_t)total
         bytesPerSecond:(double)speed eta:(double)eta;
// Moves between in progress, queued and paused. Use the methods below for the other states.
- (void)setDownload:(NSString *)identifier state:(GustDownloadEntryState)state;
- (void)finishDownload:(NSString *)identifier fileURL:(NSURL *)fileURL;
- (void)failDownload:(NSString *)identifier message:(NSString *)message;
- (void)markCancelled:(NSString *)identifier;
- (void)removeDownload:(NSString *)identifier;
- (void)clearFinished;
// Re-announce an item whose properties the backend changed directly.
- (void)itemDidChange:(GustDownloadEntry *)item;
@end

#pragma mark - Chrome

@class GustChromeView;
@protocol GustChromeViewDelegate <NSObject>
- (void)chromeView:(GustChromeView *)chromeView didSelectTabAtIndex:(NSUInteger)index;
- (void)chromeView:(GustChromeView *)chromeView didCloseTabAtIndex:(NSUInteger)index;
@optional
- (void)chromeView:(GustChromeView *)chromeView didMoveTabFromIndex:(NSUInteger)from toIndex:(NSUInteger)to;
- (void)chromeView:(GustChromeView *)chromeView didRequestAction:(GustTabAction)action
     forTabAtIndex:(NSUInteger)index;
// Escape in the address field with nothing left to revert: hand focus back to the page.
- (void)chromeViewDidCancelAddressEditing:(GustChromeView *)chromeView;
@end

// Total height of the chrome in points. The page canvas sits below it.
extern const CGFloat GustChromeHeight;

@interface GustChromeView : NSView
@property(nonatomic, weak) id<GustChromeViewDelegate> delegate;
@property(nonatomic, readonly) GustTextField *addressField;
@property(nonatomic, readonly) NSButton *backButton;
@property(nonatomic, readonly) NSButton *forwardButton;
@property(nonatomic, readonly) NSButton *reloadButton;  // Becomes a stop button while loading
@property(nonatomic, readonly) NSButton *bookmarkButton;
@property(nonatomic, readonly) NSButton *menuButton;
@property(nonatomic, readonly) NSButton *newTabButton;
@property(nonatomic, readonly) NSButton *downloadsButton;  // Hidden until a download exists
@property(nonatomic, readonly) GustDownloadsController *downloads;
@property(nonatomic) GustAddressStatus addressStatus;
@property(nonatomic) BOOL bookmarked;
// Whether the selected tab is loading. Drives the stop button and the progress bar.
@property(nonatomic) BOOL loading;
- (void)setTabItems:(NSArray<GustChromeTabItem *> *)items activeIndex:(NSUInteger)activeIndex;
// Show the downloads popover (no-op when there are no downloads).
- (void)showDownloadsPanel;
// Toggle the popover. With no downloads yet it still opens, anchored on a temporarily shown
// button, and says so.
- (void)toggleDownloadsPanel;
@property(nonatomic, readonly) BOOL downloadsPanelShown;
@end
