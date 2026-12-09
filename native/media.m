#import "media.h"

#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <AVKit/AVKit.h>
#include <math.h>

NSURL *GustMediaURL(NSString *urlString) {
    if ([urlString rangeOfCharacterFromSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].location != NSNotFound ||
        [urlString rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound ||
        [urlString containsString:@"\\"]) {
        return nil;
    }
    NSURLComponents *parts = [NSURLComponents componentsWithString:urlString];
    if (![parts.scheme.lowercaseString isEqualToString:@"https"] || parts.host.length == 0 ||
        parts.user != nil || parts.password != nil) {
        return nil;
    }
    return parts.URL;
}

@interface GustMediaController : NSWindowController <NSWindowDelegate>
@property(nonatomic, strong) AVPlayerView *playerView;
@property(nonatomic, strong) AVPlayerItem *item;
@property(nonatomic, strong) id playbackFailureObserver;
@property(nonatomic, copy) NSString *mediaTitle;
@property(nonatomic) BOOL closed;
@property(nonatomic) BOOL failed;
@end

// NSWindow's delegate is weak. Keep a controller until its window closes.
static NSMutableSet<GustMediaController *> *openMediaControllers;
static void *mediaStatusContext = &mediaStatusContext;

@implementation GustMediaController

- (instancetype)initWithURL:(NSURL *)url {
    NSWindow *window = [[NSWindow alloc]
        initWithContentRect:NSMakeRect(0, 0, 720, 405)
                  styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                            NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable
                    backing:NSBackingStoreBuffered defer:NO];
    self = [super initWithWindow:window];
    if (!self) {
        return nil;
    }

    self.mediaTitle = url.host;
    window.title = [NSString stringWithFormat:@"Loading video · %@", self.mediaTitle];
    window.releasedWhenClosed = NO;
    window.delegate = self;
    [window center];

    self.item = [AVPlayerItem playerItemWithURL:url];
    self.playerView = [[AVPlayerView alloc] initWithFrame:window.contentView.bounds];
    self.playerView.controlsStyle = AVPlayerViewControlsStyleInline;
    self.playerView.player = [AVPlayer playerWithPlayerItem:self.item];
    window.contentView = self.playerView;

    [self.item addObserver:self forKeyPath:@"status" options:NSKeyValueObservingOptionInitial |
                                                     NSKeyValueObservingOptionNew context:mediaStatusContext];
    __weak GustMediaController *weakSelf = self;
    self.playbackFailureObserver = [NSNotificationCenter.defaultCenter
        addObserverForName:AVPlayerItemFailedToPlayToEndTimeNotification object:self.item
                     queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *notification) {
        [weakSelf showPlaybackError:notification.userInfo[AVPlayerItemFailedToPlayToEndTimeErrorKey]];
    }];
    return self;
}

- (void)showPlaybackError:(NSError *)error {
    if (self.closed || self.failed) {
        return;
    }
    self.failed = YES;
    self.window.title = @"Video playback failed";
    NSAlert *alert = [[NSAlert alloc] init];
    alert.messageText = @"Couldn’t play this video";
    alert.informativeText = error.localizedDescription ?: @"The media could not be loaded.";
    [alert beginSheetModalForWindow:self.window completionHandler:nil];
}

- (void)observeValueForKeyPath:(NSString *)keyPath ofObject:(id)object
                        change:(NSDictionary<NSKeyValueChangeKey, id> *)change context:(void *)context {
    if (context != mediaStatusContext) {
        [super observeValueForKeyPath:keyPath ofObject:object change:change context:context];
        return;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        if (self.closed || self.failed) {
            return;
        }
        switch ([change[NSKeyValueChangeNewKey] integerValue]) {
            case AVPlayerItemStatusUnknown:
                break;
            case AVPlayerItemStatusReadyToPlay:
                self.window.title = [NSString stringWithFormat:@"Video · %@", self.mediaTitle];
                break;
            case AVPlayerItemStatusFailed:
                [self showPlaybackError:self.item.error];
                break;
        }
    });
}

- (void)windowWillClose:(NSNotification *)notification {
    (void)notification;
    self.closed = YES;
    [self.item removeObserver:self forKeyPath:@"status" context:mediaStatusContext];
    [NSNotificationCenter.defaultCenter removeObserver:self.playbackFailureObserver];
    [self.playerView.player pause];
    [self.playerView.player replaceCurrentItemWithPlayerItem:nil];
    [openMediaControllers removeObject:self];
}

@end

BOOL GustOpenMediaURL(NSString *urlString) {
    NSURL *url = GustMediaURL(urlString);
    if (!url) {
        return NO;
    }
    GustMediaController *controller = [[GustMediaController alloc] initWithURL:url];
    if (!controller) {
        return NO;
    }
    if (!openMediaControllers) {
        openMediaControllers = [NSMutableSet set];
    }
    [openMediaControllers addObject:controller];
    [controller showWindow:nil];
    [controller.playerView.player play];
    return YES;
}

@interface GustMediaDataLoader : NSObject <AVAssetResourceLoaderDelegate>
- (instancetype)initWithData:(NSData *)data;
- (AVURLAsset *)makeAsset;
@end

@implementation GustMediaDataLoader {
    NSData *_data;
    NSURL *_url;
}

- (instancetype)initWithData:(NSData *)data {
    self = [super init];
    if (self) {
        _data = [data copy];
        _url = [NSURL URLWithString:[NSString stringWithFormat:@"gust-media-data://buffer/%@.mp4",
                                                               NSUUID.UUID.UUIDString]];
    }
    return self;
}

- (AVURLAsset *)makeAsset {
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:_url options:@{
        AVURLAssetReferenceRestrictionsKey: @(AVAssetReferenceRestrictionForbidAll),
    }];
    [asset.resourceLoader setDelegate:self queue:dispatch_queue_create("gust.media.data", DISPATCH_QUEUE_SERIAL)];
    return asset;
}

- (BOOL)resourceLoader:(AVAssetResourceLoader *)loader
    shouldWaitForLoadingOfRequestedResource:(AVAssetResourceLoadingRequest *)request {
    (void)loader;
    if (![_url isEqual:request.request.URL]) {
        return NO;
    }

    AVAssetResourceLoadingContentInformationRequest *information = request.contentInformationRequest;
    if (information) {
        information.contentType = @"public.mpeg-4";
        information.contentLength = (long long)_data.length;
        information.byteRangeAccessSupported = YES;
        if (@available(macOS 13.0, *)) {
            information.entireLengthAvailableOnDemand = YES;
        }
    }

    AVAssetResourceLoadingDataRequest *dataRequest = request.dataRequest;
    if (dataRequest) {
        long long offset = dataRequest.currentOffset;
        long long requestedOffset = dataRequest.requestedOffset;
        NSInteger requestedLength = dataRequest.requestedLength;
        if (requestedOffset < 0 || offset < requestedOffset || requestedLength < 0) {
            [request finishLoadingWithError:[NSError errorWithDomain:NSURLErrorDomain
                                                               code:NSURLErrorBadServerResponse userInfo:nil]];
            return YES;
        }
        long long available = (long long)_data.length - offset;
        long long remaining = dataRequest.requestsAllDataToEndOfResource ? available
            : MIN(available, (long long)requestedLength - (offset - requestedOffset));
        if (remaining > 0) {
            [dataRequest respondWithData:[_data subdataWithRange:NSMakeRange((NSUInteger)offset,
                                                                            (NSUInteger)remaining)]];
        }
    }
    [request finishLoading];
    return YES;
}

@end

@interface GustInlineMediaView : NSView
- (instancetype)initWithItem:(AVPlayerItem *)item loader:(GustMediaDataLoader *)loader
                       muted:(BOOL)muted controls:(BOOL)controls update:(GustMediaUpdate)update;
- (void)stop;
@end

static void *inlineMediaStatusContext = &inlineMediaStatusContext;
static void *inlineMediaTimeControlContext = &inlineMediaTimeControlContext;

@implementation GustInlineMediaView {
    AVPlayerView *_playerView;
    AVPlayerItem *_item;
    // AVAssetResourceLoader holds its delegate weakly.
    GustMediaDataLoader *_dataLoader;
    id _playbackFailureObserver;
    id _playbackEndObserver;
    id _timeObserver;
    NSTextField *_playbackError;
    GustMediaUpdate _update;
    BOOL _controls;
    BOOL _reportedMetadata;
    BOOL _playingRequested;
    BOOL _ended;
    double _lastTimeUpdate;
}

- (instancetype)initWithItem:(AVPlayerItem *)item loader:(GustMediaDataLoader *)loader
                       muted:(BOOL)muted controls:(BOOL)controls update:(GustMediaUpdate)update {
    self = [super initWithFrame:NSZeroRect];
    if (!self) {
        return nil;
    }

    _controls = controls;
    _update = [update copy];
    self.clipsToBounds = YES;
    _item = item;
    _dataLoader = loader;
    _playerView = [[AVPlayerView alloc] initWithFrame:self.bounds];
    _playerView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    _playerView.controlsStyle = controls ? AVPlayerViewControlsStyleInline : AVPlayerViewControlsStyleNone;
    _playerView.showsFullScreenToggleButton = NO;
    _playerView.allowsPictureInPicturePlayback = NO;
    _playerView.player = [AVPlayer playerWithPlayerItem:_item];
    _playerView.player.muted = muted;
    [self addSubview:_playerView];

    [_item addObserver:self forKeyPath:@"status" options:NSKeyValueObservingOptionInitial |
                                               NSKeyValueObservingOptionNew context:inlineMediaStatusContext];
    __weak GustInlineMediaView *weakSelf = self;
    _playbackFailureObserver = [NSNotificationCenter.defaultCenter
        addObserverForName:AVPlayerItemFailedToPlayToEndTimeNotification object:_item
                     queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *notification) {
        (void)notification;
        [weakSelf showPlaybackError];
    }];
    _playbackEndObserver = [NSNotificationCenter.defaultCenter
        addObserverForName:AVPlayerItemDidPlayToEndTimeNotification object:_item
                     queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *notification) {
        (void)notification;
        [weakSelf didEndPlayback];
    }];
    if (_update) {
        [_playerView.player addObserver:self forKeyPath:@"timeControlStatus"
                               options:NSKeyValueObservingOptionNew context:inlineMediaTimeControlContext];
        _timeObserver = [_playerView.player addPeriodicTimeObserverForInterval:CMTimeMake(1, 4)
                                   queue:dispatch_get_main_queue() usingBlock:^(CMTime time) {
            (void)time;
            [weakSelf updatePlaybackTime];
        }];
    }
    [_playerView.player play];
    return self;
}

- (NSView *)hitTest:(NSPoint)point {
    NSView *hit = [super hitTest:point];
    return hit && !_controls ? self : hit;
}

- (void)mouseDown:(NSEvent *)event {
    if (!_controls && _item && !_playbackError) {
        if (_playerView.player.timeControlStatus == AVPlayerTimeControlStatusPaused) {
            if (_ended) {
                [_playerView.player seekToTime:kCMTimeZero];
            }
            [_playerView.player play];
        } else {
            [_playerView.player pause];
        }
        return;
    }
    [super mouseDown:event];
}

- (void)report:(GustMediaEvent)event {
    GustMediaUpdate update = _update;
    if (!_item || !update) {
        return;
    }
    double duration = CMTimeGetSeconds(_item.duration);
    double currentTime = CMTimeGetSeconds(_playerView.player.currentTime);
    update(event, isfinite(currentTime) && currentTime >= 0 ? currentTime : 0,
           isfinite(duration) && duration >= 0 ? duration : NAN);
}

- (void)reportMetadataIfReady {
    if (!_reportedMetadata && _item.status == AVPlayerItemStatusReadyToPlay) {
        _reportedMetadata = YES;
        [self report:GustMediaEventLoadedMetadata];
    }
}

- (void)updatePlaybackTime {
    [self reportMetadataIfReady];
    if (!_item || !_reportedMetadata || _ended || _playbackError) {
        return;
    }
    double currentTime = CMTimeGetSeconds(_playerView.player.currentTime);
    if (isfinite(currentTime) && fabs(currentTime - _lastTimeUpdate) >= 0.001) {
        _lastTimeUpdate = currentTime;
        [self report:GustMediaEventTimeUpdate];
    }
}

- (void)didEndPlayback {
    if (!_item || _ended || _playbackError) {
        return;
    }
    [self updatePlaybackTime];
    _ended = YES;
    _playingRequested = NO;
    [self report:GustMediaEventEnded];
}

- (void)reportTimeControlStatus:(AVPlayerTimeControlStatus)status {
    if (!_item || _playbackError) {
        return;
    }
    if (status == AVPlayerTimeControlStatusPaused) {
        // AVPlayer pauses at the end and posts its own end notification.
        CMTime currentTime = _playerView.player.currentTime;
        CMTime duration = _item.duration;
        BOOL atEnd = CMTIME_IS_NUMERIC(currentTime) && CMTIME_IS_NUMERIC(duration) &&
                     CMTimeCompare(currentTime, duration) >= 0;
        if (_playingRequested && !atEnd) {
            _playingRequested = NO;
            [self report:GustMediaEventPause];
        }
        return;
    }
    _ended = NO;
    if (!_playingRequested) {
        _playingRequested = YES;
        [self report:GustMediaEventPlay];
    }
    if (status == AVPlayerTimeControlStatusPlaying) {
        [self reportMetadataIfReady];
        [self report:GustMediaEventPlaying];
    }
}

- (void)showPlaybackError {
    if (!_item || _playbackError) {
        return;
    }
    _playbackError = [NSTextField labelWithString:@"Couldn’t play this video"];
    _playbackError.alignment = NSTextAlignmentCenter;
    _playbackError.textColor = NSColor.whiteColor;
    _playbackError.backgroundColor = NSColor.blackColor;
    _playbackError.drawsBackground = YES;
    _playbackError.translatesAutoresizingMaskIntoConstraints = NO;
    [self addSubview:_playbackError positioned:NSWindowAbove relativeTo:_playerView];
    [NSLayoutConstraint activateConstraints:@[
        [_playbackError.leadingAnchor constraintEqualToAnchor:self.leadingAnchor],
        [_playbackError.trailingAnchor constraintEqualToAnchor:self.trailingAnchor],
        [_playbackError.centerYAnchor constraintEqualToAnchor:self.centerYAnchor],
    ]];
    [self report:GustMediaEventError];
}

- (void)observeValueForKeyPath:(NSString *)keyPath ofObject:(id)object
                        change:(NSDictionary<NSKeyValueChangeKey, id> *)change context:(void *)context {
    if (context == inlineMediaTimeControlContext) {
        AVPlayerTimeControlStatus status = [change[NSKeyValueChangeNewKey] integerValue];
        dispatch_async(dispatch_get_main_queue(), ^{
            [self reportTimeControlStatus:status];
        });
        return;
    }
    if (context != inlineMediaStatusContext) {
        [super observeValueForKeyPath:keyPath ofObject:object change:change context:context];
        return;
    }
    AVPlayerItemStatus status = [change[NSKeyValueChangeNewKey] integerValue];
    dispatch_async(dispatch_get_main_queue(), ^{
        if (status == AVPlayerItemStatusFailed) {
            [self showPlaybackError];
        } else if (status == AVPlayerItemStatusReadyToPlay) {
            [self reportMetadataIfReady];
        }
    });
}

- (void)stop {
    if (!_item) {
        return;
    }
    [_item removeObserver:self forKeyPath:@"status" context:inlineMediaStatusContext];
    [NSNotificationCenter.defaultCenter removeObserver:_playbackFailureObserver];
    [NSNotificationCenter.defaultCenter removeObserver:_playbackEndObserver];
    if (_timeObserver) {
        [_playerView.player removeObserver:self forKeyPath:@"timeControlStatus"
                                  context:inlineMediaTimeControlContext];
        [_playerView.player removeTimeObserver:_timeObserver];
        _timeObserver = nil;
    }
    _update = nil;
    [_playerView.player pause];
    [_playerView.player replaceCurrentItemWithPlayerItem:nil];
    _playerView.player = nil;
    _item = nil;
    _dataLoader = nil;
    _playbackFailureObserver = nil;
}

- (void)dealloc {
    [self stop];
}

@end

NSView *GustMakeInlineMediaView(NSString *urlString, BOOL muted, BOOL controls) {
    return GustMakeInlineMediaViewWithUpdates(urlString, muted, controls, nil);
}

NSView *GustMakeInlineMediaViewWithUpdates(NSString *urlString, BOOL muted, BOOL controls,
                                        GustMediaUpdate update) {
    NSURL *url = GustMediaURL(urlString);
    if (!url) {
        return nil;
    }
    AVPlayerItem *item = [AVPlayerItem playerItemWithURL:url];
    return [[GustInlineMediaView alloc] initWithItem:item loader:nil muted:muted controls:controls update:update];
}

NSView *GustMakeInlineMediaViewWithData(NSData *data, BOOL muted, BOOL controls, GustMediaUpdate update) {
    if (data.length == 0 || data.length > 32 * 1024 * 1024) {
        return nil;
    }
    GustMediaDataLoader *loader = [[GustMediaDataLoader alloc] initWithData:data];
    AVPlayerItem *item = [AVPlayerItem playerItemWithAsset:[loader makeAsset]];
    return [[GustInlineMediaView alloc] initWithItem:item loader:loader muted:muted controls:controls update:update];
}

void GustStopInlineMediaView(NSView *view) {
    if ([view isKindOfClass:GustInlineMediaView.class]) {
        [(GustInlineMediaView *)view stop];
        [view removeFromSuperview];
    }
}
