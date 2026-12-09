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
NS_ASSUME_NONNULL_BEGIN
FOUNDATION_EXPORT NSString *GustDownloadSanitizeFilename(NSString *_Nullable name);
FOUNDATION_EXPORT NSString *_Nullable GustDownloadFilenameFromContentDisposition(NSString *_Nullable header,
                                                                                BOOL *_Nullable isAttachment);
FOUNDATION_EXPORT BOOL GustDownloadIsDangerousFilename(NSString *_Nullable name, NSString *_Nullable mimeType);
FOUNDATION_EXPORT BOOL GustDownloadShouldHandleResponse(NSString *_Nullable contentType,
                                                       NSString *_Nullable contentDisposition);
NS_ASSUME_NONNULL_END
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

#ifdef __cplusplus
}
#endif

#endif
