// Gust downloads manager: public interface.
//
// Objective-C callers (app.m, chrome.m, net.m) use GustDownloadManager directly.
// Rust and plain C callers use the gust_downloads_* functions at the bottom.
// docs/DOWNLOADS.md lists the few lines each integration point needs.

#ifndef GUST_DOWNLOADS_H
#define GUST_DOWNLOADS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __OBJC__
#import <Foundation/Foundation.h>

// Objective-C forms of the string helpers (same behavior as the gust_download_* C functions).
FOUNDATION_EXPORT NSString *GustDownloadSanitizeFilename(NSString *name);
FOUNDATION_EXPORT NSString *GustDownloadFilenameFromContentDisposition(NSString *header,
                                                                       BOOL *isAttachment);
FOUNDATION_EXPORT BOOL GustDownloadIsDangerousFilename(NSString *name, NSString *mimeType);
FOUNDATION_EXPORT BOOL GustDownloadShouldHandleResponse(NSString *contentType,
                                                        NSString *contentDisposition);

FOUNDATION_EXPORT NSErrorDomain const GustDownloadErrorDomain;

typedef NS_ENUM(NSInteger, GustDownloadState) {
    GustDownloadStateQueued = 0,  // waiting for a free slot
    GustDownloadStateDownloading = 1,
    GustDownloadStatePaused = 2,  // also the state of an interrupted download after relaunch
    GustDownloadStateCompleted = 3,
    GustDownloadStateFailed = 4,
    GustDownloadStateCancelled = 5,
};

typedef NS_ENUM(NSInteger, GustDownloadEventKind) {
    GustDownloadEventAdded,
    GustDownloadEventProgress,      // bytes, speed and ETA changed (throttled to ~4 per second)
    GustDownloadEventStateChanged,  // state, name, error or flags changed
    GustDownloadEventRemoved,
};

// An immutable snapshot of one download. Safe to keep and to read from any thread.
@interface GustDownloadItem : NSObject <NSCopying>
@property(nonatomic, readonly, copy) NSString *identifier;
@property(nonatomic, readonly, copy) NSString *URLString;
@property(nonatomic, readonly, copy) NSString *directory;
// Final file name; empty until the server's response has chosen one.
@property(nonatomic, readonly, copy) NSString *filename;
// Where the finished file is (or will be); nil until the name is known.
@property(nonatomic, readonly, copy) NSString *destinationPath;
@property(nonatomic, readonly, copy) NSString *partialPath;
@property(nonatomic, readonly) GustDownloadState state;
@property(nonatomic, readonly) int64_t receivedBytes;
@property(nonatomic, readonly) int64_t totalBytes;  // -1 when unknown
@property(nonatomic, readonly) double bytesPerSecond;
@property(nonatomic, readonly) double etaSeconds;  // -1 when unknown
// True for executable-like files. The UI should warn before opening them.
@property(nonatomic, readonly) BOOL dangerous;
@property(nonatomic, readonly) BOOL quarantined;  // com.apple.quarantine was applied
@property(nonatomic, readonly) BOOL resumable;    // can continue with a Range request
@property(nonatomic, readonly, copy) NSString *error;
@property(nonatomic, readonly, copy) NSString *mimeType;
@property(nonatomic, readonly, copy) NSDate *createdAt;
@property(nonatomic, readonly, copy) NSDate *completedAt;
@property(nonatomic, readonly, copy) NSString *stateName;  // queued, downloading, paused, ...
- (NSDictionary<NSString *, id> *)dictionaryRepresentation;  // JSON-safe
@end

typedef void (^GustDownloadEventHandler)(GustDownloadItem *item, GustDownloadEventKind kind);

@protocol GustDownloadManagerDelegate <NSObject>
@optional
- (void)downloadManager:(id)manager
      didUpdateDownload:(GustDownloadItem *)item
                   kind:(GustDownloadEventKind)kind;
@end

// Thread-safe. Methods may be called from any thread. Events arrive on `callbackQueue`
// (the main queue for the shared manager).
@interface GustDownloadManager : NSObject
// Lazily created: ~/Downloads and ~/Library/Application Support/Gust/downloads.json.
+ (GustDownloadManager *)sharedManager;
// `directory` nil means ~/Downloads. `stateFile` nil disables persistence.
// `callbackQueue` nil means the main queue. maxConcurrent is clamped to 1...16.
- (instancetype)initWithDirectory:(NSString *)directory
                        stateFile:(NSString *)stateFile
                    maxConcurrent:(NSUInteger)maxConcurrent
                     maxFileBytes:(uint64_t)maxFileBytes
                    callbackQueue:(dispatch_queue_t)callbackQueue NS_DESIGNATED_INITIALIZER;
- (instancetype)init NS_UNAVAILABLE;

@property(copy) GustDownloadEventHandler eventHandler;
@property(weak) id<GustDownloadManagerDelegate> delegate;
@property(nonatomic, readonly, copy) NSString *directory;
@property(nonatomic, readonly) NSUInteger maxConcurrent;
@property(nonatomic, readonly) uint64_t maxFileBytes;
// TEST ONLY: trust one DER root certificate for loopback hosts, as net.m's fixture does.
@property(copy) NSData *fixtureRootCertificate;

// Starts a download. Only absolute https URLs without credentials are accepted.
// `suggestedName` is a fallback used when the response has no Content-Disposition name.
- (GustDownloadItem *)startDownloadWithURL:(NSString *)URLString
                             suggestedName:(NSString *)suggestedName
                                     error:(NSError **)error;
- (NSArray<GustDownloadItem *> *)downloads;  // oldest first
- (GustDownloadItem *)downloadWithIdentifier:(NSString *)identifier;
// Stops all transfers, keeps partial files and writes the list. Call before releasing a
// manager; the session retains it until then.
- (void)invalidate;
@end
#endif

#ifdef __cplusplus
extern "C" {
#endif

// ---------------------------------------------------------------------------
// Speed and ETA meter (plain C so it can be tested and reused without Foundation).
// Samples are decimated to one per 100 ms and averaged over a 5 second window.
// ---------------------------------------------------------------------------

#define GUST_SPEED_SAMPLES 64
#define GUST_SPEED_WINDOW_SECONDS 5.0

typedef struct GustSpeedMeter {
    double times[GUST_SPEED_SAMPLES];
    uint64_t bytes[GUST_SPEED_SAMPLES];
    uint32_t head;   // index of the oldest sample
    uint32_t count;  // stored samples
    double pending_time;
    uint64_t pending_bytes;
    int has_pending;
} GustSpeedMeter;

void gust_speed_reset(GustSpeedMeter *meter);
// `now` is any monotonic clock in seconds. `total_bytes` is the cumulative byte count.
void gust_speed_record(GustSpeedMeter *meter, double now, uint64_t total_bytes);
// Bytes per second over the recent window; 0 when stalled or unknown.
double gust_speed_bytes_per_second(const GustSpeedMeter *meter, double now);
// Seconds remaining at the current speed, or -1 when it cannot be estimated.
double gust_speed_eta_seconds(const GustSpeedMeter *meter, double now, uint64_t remaining_bytes);

// ---------------------------------------------------------------------------
// Pure string helpers, in plain C for tests and for net.m. Output is always
// NUL terminated and truncated to `capacity` bytes. They return the length written
// (excluding the NUL), or 0 when the input yields nothing.
// ---------------------------------------------------------------------------

// Reduce an untrusted name to one safe path component (no separators, no control or
// bidirectional-override characters, no leading dots, at most 200 UTF-8 bytes).
// Never returns an empty string: falls back to "download".
size_t gust_download_sanitize_filename(const char *name, char *out, size_t capacity);
// Parse a Content-Disposition value. Prefers RFC 5987 `filename*` over `filename`.
// Writes the unsanitized filename (empty if none) and sets *is_attachment (may be NULL).
size_t gust_download_parse_content_disposition(const char *header, char *out, size_t capacity,
                                               int *is_attachment);
// Nonzero for executable or script-like extensions and MIME types.
int gust_download_is_dangerous(const char *filename, const char *mime_type);
// Nonzero when a navigation response should become a download instead of a page:
// Content-Disposition: attachment, or a MIME type the engine cannot display.
int gust_download_should_handle_response(const char *content_type, const char *content_disposition);

// ---------------------------------------------------------------------------
// C API for Rust and plain C callers. A manager is an opaque handle; NULL means the
// shared manager. Functions returning int return 1 on success and 0 on failure.
// ---------------------------------------------------------------------------

typedef void *GustDownloadManagerRef;

typedef struct GustDownloadInfo {
    char identifier[40];
    int32_t state;  // GustDownloadState
    int64_t received_bytes;
    int64_t total_bytes;  // -1 unknown
    double bytes_per_second;
    double eta_seconds;  // -1 unknown
    int32_t dangerous;
    int32_t quarantined;
    int32_t resumable;
    char filename[256];
    char path[1024];
    char error[256];
    char mime_type[128];
} GustDownloadInfo;

// Receives one JSON object per event: {"event":"progress","download":{...}}.
typedef void (*GustDownloadEventCallback)(const char *event_json, void *context);

GustDownloadManagerRef gust_downloads_shared(void);
// Events from managers made here arrive on a private serial queue, not the main queue.
GustDownloadManagerRef gust_downloads_create(const char *directory, const char *state_file,
                                             uint32_t max_concurrent, uint64_t max_file_bytes);
void gust_downloads_destroy(GustDownloadManagerRef manager);
void gust_downloads_set_event_callback(GustDownloadManagerRef manager,
                                       GustDownloadEventCallback callback, void *context);
// TEST ONLY: see GustDownloadManager.fixtureRootCertificate.
void gust_downloads_set_fixture_root(GustDownloadManagerRef manager, const uint8_t *der,
                                     size_t length);
int gust_downloads_start(GustDownloadManagerRef manager, const char *url, const char *suggested_name,
                         char *identifier_out, size_t identifier_capacity, char *error_out,
                         size_t error_capacity);
int gust_downloads_info(GustDownloadManagerRef manager, const char *identifier,
                        GustDownloadInfo *out);
// Malloc'd JSON array of every download; release with gust_downloads_free_string.
char *gust_downloads_list_json(GustDownloadManagerRef manager);
void gust_downloads_free_string(char *text);

#ifdef __cplusplus
}
#endif

#endif
