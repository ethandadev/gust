#import <Foundation/Foundation.h>

@class NSView;

NS_ASSUME_NONNULL_BEGIN

NSURL *_Nullable GustMediaURL(NSString *urlString);

// Opens a player window and starts loading the media. Call on the main thread.
BOOL GustOpenMediaURL(NSString *urlString);

// Call on the main thread after the user activates a visible video element.
NSView *_Nullable GustMakeInlineMediaView(NSString *urlString, BOOL muted, BOOL controls);

typedef NS_ENUM(uint8_t, GustMediaEvent) {
    GustMediaEventLoadedMetadata,
    GustMediaEventPlay,
    GustMediaEventPlaying,
    GustMediaEventPause,
    GustMediaEventTimeUpdate,
    GustMediaEventEnded,
    GustMediaEventError,
};

// Delivered on the main thread. Duration is NaN until the player knows it.
typedef void (^GustMediaUpdate)(GustMediaEvent event, double currentTime, double duration);
NSView *_Nullable GustMakeInlineMediaViewWithUpdates(NSString *urlString, BOOL muted, BOOL controls,
                                                  GustMediaUpdate _Nullable update);
// Plays a completed fragmented MP4 from bounded in-memory data. Call on the main thread.
NSView *_Nullable GustMakeInlineMediaViewWithData(NSData *data, BOOL muted, BOOL controls,
                                                GustMediaUpdate _Nullable update);
void GustStopInlineMediaView(NSView *view);

NS_ASSUME_NONNULL_END
