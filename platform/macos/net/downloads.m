#import <Foundation/Foundation.h>
#include <math.h>
#include <string.h>

#import "downloads.h"

// ===========================================================================
// Speed and ETA
// ===========================================================================

static const double kSpeedMinimumSpacing = 0.1;
static const double kSpeedMinimumSpan = 0.25;

void gust_speed_reset(GustSpeedMeter *meter) {
    memset(meter, 0, sizeof(*meter));
}

static void SpeedAppend(GustSpeedMeter *meter, double time, uint64_t bytes) {
    if (meter->count == GUST_SPEED_SAMPLES) {
        meter->head = (meter->head + 1) % GUST_SPEED_SAMPLES;
        meter->count--;
    }
    uint32_t index = (meter->head + meter->count) % GUST_SPEED_SAMPLES;
    meter->times[index] = time;
    meter->bytes[index] = bytes;
    meter->count++;
}

void gust_speed_record(GustSpeedMeter *meter, double now, uint64_t total_bytes) {
    if (meter->count == 0) {
        SpeedAppend(meter, now, total_bytes);
        return;
    }
    uint32_t newest = (meter->head + meter->count - 1) % GUST_SPEED_SAMPLES;
    if (now < meter->times[newest]) {
        now = meter->times[newest];  // tolerate a clock that stepped back
    }
    if (now - meter->times[newest] >= kSpeedMinimumSpacing) {
        SpeedAppend(meter, now, total_bytes);
        meter->has_pending = 0;
    } else {
        // Too close to the stored sample: remember it so the latest bytes still count.
        meter->pending_time = now;
        meter->pending_bytes = total_bytes;
        meter->has_pending = 1;
    }
}

double gust_speed_bytes_per_second(const GustSpeedMeter *meter, double now) {
    if (meter->count == 0) {
        return 0;
    }
    uint32_t last = (meter->head + meter->count - 1) % GUST_SPEED_SAMPLES;
    double newestTime = meter->times[last];
    uint64_t newestBytes = meter->bytes[last];
    if (meter->has_pending && meter->pending_time >= newestTime) {
        newestTime = meter->pending_time;
        newestBytes = meter->pending_bytes;
    }
    double end = now > newestTime ? now : newestTime;
    double start = end - GUST_SPEED_WINDOW_SECONDS;

    // The oldest sample inside the window anchors the rate. A sample that predates the
    // window is used only if nothing newer exists, so a long stall reads as zero.
    double anchorTime = newestTime;
    uint64_t anchorBytes = newestBytes;
    for (uint32_t offset = 0; offset < meter->count; offset++) {
        uint32_t index = (meter->head + offset) % GUST_SPEED_SAMPLES;
        if (meter->times[index] >= start) {
            anchorTime = meter->times[index];
            anchorBytes = meter->bytes[index];
            break;
        }
    }
    if (newestBytes <= anchorBytes) {
        return 0;
    }
    double span = end - anchorTime;
    if (span < kSpeedMinimumSpan) {
        span = kSpeedMinimumSpan;
    }
    return (double)(newestBytes - anchorBytes) / span;
}

double gust_speed_eta_seconds(const GustSpeedMeter *meter, double now, uint64_t remaining_bytes) {
    double rate = gust_speed_bytes_per_second(meter, now);
    if (rate < 1.0) {
        return -1;
    }
    return (double)remaining_bytes / rate;
}

// ===========================================================================
// Filename handling
// ===========================================================================

// Bytes kept from a sanitized name: leaves room for " (9999)" and ".download" inside 255.
static const NSUInteger kMaxFilenameBytes = 200;
static NSString *const kFallbackFilename = @"download";

static BOOL IsStrippedCharacter(unichar c) {
    if (c < 0x20 || (c >= 0x7F && c <= 0x9F)) {
        return YES;  // C0/C1 controls
    }
    // Zero-width and bidirectional formatting characters: these let "gpj.exe" display
    // as "exe.jpg" and hide real extensions.
    return (c >= 0x200B && c <= 0x200F) || (c >= 0x202A && c <= 0x202E) ||
           (c >= 0x2060 && c <= 0x2064) || (c >= 0x2066 && c <= 0x2069) || c == 0xFEFF ||
           c == 0xFFFC || c == 0xFFFD || c == 0x061C;
}

static BOOL IsReplacedCharacter(unichar c) {
    return c == ':' || c == '*' || c == '?' || c == '"' || c == '<' || c == '>' || c == '|';
}

// Truncates to at most `limit` UTF-8 bytes on a composed-character boundary, keeping
// the extension (up to 16 bytes) so a long name still ends in its real type.
static NSString *TruncateFilename(NSString *name, NSUInteger limit) {
    if ([name lengthOfBytesUsingEncoding:NSUTF8StringEncoding] <= limit) {
        return name;
    }
    NSString *extension = @"";
    NSRange dot = [name rangeOfString:@"." options:NSBackwardsSearch];
    if (dot.location != NSNotFound && dot.location > 0) {
        NSString *candidate = [name substringFromIndex:dot.location];
        if ([candidate lengthOfBytesUsingEncoding:NSUTF8StringEncoding] <= 16) {
            extension = candidate;
        }
    }
    NSString *stem = extension.length ? [name substringToIndex:dot.location] : name;
    NSUInteger budget = limit - [extension lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
    NSMutableString *kept = [NSMutableString string];
    __block NSUInteger used = 0;
    [stem enumerateSubstringsInRange:NSMakeRange(0, stem.length)
                             options:NSStringEnumerationByComposedCharacterSequences
                          usingBlock:^(NSString *piece, NSRange range, NSRange enclosing, BOOL *stop) {
        (void)range;
        (void)enclosing;
        NSUInteger bytes = [piece lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
        if (used + bytes > budget) {
            *stop = YES;
            return;
        }
        [kept appendString:piece];
        used += bytes;
    }];
    return [kept stringByAppendingString:extension];
}

NSString *GustDownloadSanitizeFilename(NSString *name) {
    NSString *input = name ?: @"";
    // Take the last path component under either separator so "../../x" and "..\\x" become "x".
    NSMutableString *flat = [input mutableCopy];
    [flat replaceOccurrencesOfString:@"\\" withString:@"/" options:0 range:NSMakeRange(0, flat.length)];
    while ([flat hasSuffix:@"/"]) {
        [flat deleteCharactersInRange:NSMakeRange(flat.length - 1, 1)];
    }
    NSRange slash = [flat rangeOfString:@"/" options:NSBackwardsSearch];
    NSString *component = slash.location == NSNotFound ? flat : [flat substringFromIndex:slash.location + 1];

    NSMutableString *clean = [NSMutableString stringWithCapacity:component.length];
    for (NSUInteger index = 0; index < component.length; index++) {
        unichar c = [component characterAtIndex:index];
        if (IsStrippedCharacter(c)) {
            continue;
        }
        if (IsReplacedCharacter(c)) {
            c = '_';
        }
        [clean appendFormat:@"%C", c];
    }

    NSCharacterSet *edge = [NSCharacterSet characterSetWithCharactersInString:@" \t."];
    NSString *result = [clean precomposedStringWithCanonicalMapping];
    // Leading dots would hide the file or form ".."; trailing dots and spaces are
    // ignored by some systems and hide the real extension.
    NSUInteger start = 0;
    while (start < result.length && [edge characterIsMember:[result characterAtIndex:start]]) {
        start++;
    }
    NSUInteger end = result.length;
    while (end > start && [edge characterIsMember:[result characterAtIndex:end - 1]]) {
        end--;
    }
    result = [result substringWithRange:NSMakeRange(start, end - start)];
    if (result.length == 0) {
        return kFallbackFilename;
    }
    result = TruncateFilename(result, kMaxFilenameBytes);
    return result.length ? result : kFallbackFilename;
}

// ---- Content-Disposition ---------------------------------------------------

static NSData *PercentDecode(NSString *text) {
    NSData *ascii = [text dataUsingEncoding:NSASCIIStringEncoding];
    if (ascii == nil) {
        return nil;
    }
    const uint8_t *bytes = ascii.bytes;
    NSMutableData *out = [NSMutableData dataWithCapacity:ascii.length];
    for (NSUInteger i = 0; i < ascii.length; i++) {
        if (bytes[i] == '%') {
            if (i + 2 >= ascii.length) {
                return nil;
            }
            int hi = -1, lo = -1;
            uint8_t a = bytes[i + 1], b = bytes[i + 2];
            hi = (a >= '0' && a <= '9') ? a - '0' : (a >= 'a' && a <= 'f') ? a - 'a' + 10 : (a >= 'A' && a <= 'F') ? a - 'A' + 10 : -1;
            lo = (b >= '0' && b <= '9') ? b - '0' : (b >= 'a' && b <= 'f') ? b - 'a' + 10 : (b >= 'A' && b <= 'F') ? b - 'A' + 10 : -1;
            if (hi < 0 || lo < 0) {
                return nil;
            }
            uint8_t value = (uint8_t)(hi * 16 + lo);
            [out appendBytes:&value length:1];
            i += 2;
        } else {
            [out appendBytes:bytes + i length:1];
        }
    }
    return out;
}

// RFC 5987: charset'language'percent-encoded-value
static NSString *DecodeExtendedValue(NSString *value) {
    NSRange first = [value rangeOfString:@"'"];
    if (first.location == NSNotFound) {
        return nil;
    }
    NSRange second = [value rangeOfString:@"'" options:0
                                    range:NSMakeRange(NSMaxRange(first), value.length - NSMaxRange(first))];
    if (second.location == NSNotFound) {
        return nil;
    }
    NSString *charset = [[value substringToIndex:first.location] lowercaseString];
    NSString *encoded = [value substringFromIndex:NSMaxRange(second)];
    NSStringEncoding encoding;
    if ([charset isEqualToString:@"utf-8"]) {
        encoding = NSUTF8StringEncoding;
    } else if ([charset isEqualToString:@"iso-8859-1"]) {
        encoding = NSISOLatin1StringEncoding;
    } else {
        return nil;
    }
    NSData *bytes = PercentDecode(encoded);
    if (bytes == nil || bytes.length == 0) {
        return nil;
    }
    return [[NSString alloc] initWithData:bytes encoding:encoding];
}

// RFC 2047 encoded words (=?UTF-8?B?...?= and =?UTF-8?Q?...?=), which some servers
// put inside a quoted filename.
static NSString *DecodeEncodedWord(NSString *value) {
    if (![value hasPrefix:@"=?"] || ![value hasSuffix:@"?="]) {
        return nil;
    }
    NSArray<NSString *> *parts = [[value substringWithRange:NSMakeRange(2, value.length - 4)] componentsSeparatedByString:@"?"];
    if (parts.count != 3) {
        return nil;
    }
    NSString *charset = parts[0].lowercaseString;
    NSStringEncoding encoding = [charset isEqualToString:@"utf-8"] ? NSUTF8StringEncoding
                              : [charset isEqualToString:@"iso-8859-1"] ? NSISOLatin1StringEncoding : 0;
    if (encoding == 0) {
        return nil;
    }
    NSData *bytes = nil;
    if ([parts[1].uppercaseString isEqualToString:@"B"]) {
        bytes = [[NSData alloc] initWithBase64EncodedString:parts[2] options:0];
    } else if ([parts[1].uppercaseString isEqualToString:@"Q"]) {
        NSString *q = [[parts[2] stringByReplacingOccurrencesOfString:@"_" withString:@" "]
                       stringByReplacingOccurrencesOfString:@"=" withString:@"%"];
        // Spaces from "_" must survive percent decoding, which only accepts ASCII.
        bytes = PercentDecode(q);
    }
    return bytes ? [[NSString alloc] initWithData:bytes encoding:encoding] : nil;
}

// Servers often send raw UTF-8 in a plain filename; Foundation hands those bytes back as
// Latin-1 characters. Reinterpret when the result is valid UTF-8 and contains non-ASCII.
static NSString *RepairLatin1Mojibake(NSString *value) {
    NSData *latin1 = [value dataUsingEncoding:NSISOLatin1StringEncoding allowLossyConversion:NO];
    if (latin1 == nil) {
        return value;
    }
    BOOL nonASCII = NO;
    const uint8_t *bytes = latin1.bytes;
    for (NSUInteger i = 0; i < latin1.length; i++) {
        if (bytes[i] >= 0x80) {
            nonASCII = YES;
            break;
        }
    }
    if (!nonASCII) {
        return value;
    }
    NSString *utf8 = [[NSString alloc] initWithData:latin1 encoding:NSUTF8StringEncoding];
    return utf8 ?: value;
}

static NSString *Trimmed(NSString *text) {
    return [text stringByTrimmingCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@" \t"]];
}

// Splits on ';' outside quoted strings.
static NSArray<NSString *> *SplitParameters(NSString *header) {
    NSMutableArray<NSString *> *parts = [NSMutableArray array];
    NSMutableString *current = [NSMutableString string];
    BOOL quoted = NO;
    for (NSUInteger i = 0; i < header.length; i++) {
        unichar c = [header characterAtIndex:i];
        if (quoted && c == '\\' && i + 1 < header.length) {
            [current appendFormat:@"%C%C", c, [header characterAtIndex:++i]];
            continue;
        }
        if (c == '"') {
            quoted = !quoted;
        }
        if (c == ';' && !quoted) {
            [parts addObject:current];
            current = [NSMutableString string];
        } else {
            [current appendFormat:@"%C", c];
        }
    }
    [parts addObject:current];
    return parts;
}

static NSString *UnquoteParameter(NSString *value) {
    value = Trimmed(value);
    if (value.length >= 2 && [value hasPrefix:@"\""]) {
        NSMutableString *out = [NSMutableString string];
        for (NSUInteger i = 1; i < value.length; i++) {
            unichar c = [value characterAtIndex:i];
            if (c == '\\' && i + 1 < value.length) {
                [out appendFormat:@"%C", [value characterAtIndex:++i]];
            } else if (c == '"') {
                break;
            } else {
                [out appendFormat:@"%C", c];
            }
        }
        return out;
    }
    return value;
}

NSString *GustDownloadFilenameFromContentDisposition(NSString *header, BOOL *isAttachment) {
    if (isAttachment) {
        *isAttachment = NO;
    }
    if (header.length == 0 || header.length > 8192) {
        return nil;
    }
    NSArray<NSString *> *parts = SplitParameters(header);
    if (isAttachment) {
        *isAttachment = [Trimmed(parts[0]).lowercaseString isEqualToString:@"attachment"];
    }
    NSString *plain = nil;
    NSString *extended = nil;
    for (NSUInteger i = 1; i < parts.count; i++) {
        NSRange equals = [parts[i] rangeOfString:@"="];
        if (equals.location == NSNotFound) {
            continue;
        }
        NSString *name = Trimmed([parts[i] substringToIndex:equals.location]).lowercaseString;
        NSString *value = [parts[i] substringFromIndex:equals.location + 1];
        if ([name isEqualToString:@"filename*"] && extended == nil) {
            extended = DecodeExtendedValue(Trimmed(value));
        } else if ([name isEqualToString:@"filename"] && plain == nil) {
            NSString *raw = UnquoteParameter(value);
            plain = DecodeEncodedWord(raw) ?: RepairLatin1Mojibake(raw);
        }
    }
    NSString *chosen = extended.length ? extended : plain;
    return chosen.length ? chosen : nil;
}

// ---- Dangerous types -------------------------------------------------------

BOOL GustDownloadIsDangerousFilename(NSString *name, NSString *mimeType) {
    static NSSet<NSString *> *extensions;
    static NSSet<NSString *> *types;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        extensions = [NSSet setWithArray:@[
            // macOS bundles, installers and scripts
            @"app", @"pkg", @"mpkg", @"dmg", @"command", @"tool", @"terminal", @"workflow", @"action",
            @"scpt", @"scptd", @"applescript", @"sh", @"bash", @"zsh", @"csh", @"ksh", @"pl", @"py",
            @"rb", @"php", @"plugin", @"service", @"prefpane", @"saver", @"kext", @"dylib", @"osax",
            @"webloc", @"inetloc", @"fileloc", @"xpi", @"crx", @"jar", @"jnlp", @"iso", @"img",
            // Windows and cross-platform executables
            @"exe", @"msi", @"bat", @"cmd", @"com", @"scr", @"pif", @"vbs", @"vbe", @"js", @"jse",
            @"wsf", @"wsh", @"ps1", @"lnk", @"hta", @"reg", @"dll", @"cpl", @"apk", @"deb", @"rpm",
            // Office macro documents
            @"docm", @"xlsm", @"pptm", @"dotm", @"xltm", @"potm",
        ]];
        types = [NSSet setWithArray:@[
            @"application/x-msdownload", @"application/x-msdos-program", @"application/x-sh",
            @"application/x-csh", @"application/x-apple-diskimage", @"application/x-executable",
            @"application/x-mach-binary", @"application/vnd.microsoft.portable-executable",
            @"application/java-archive", @"application/x-bat", @"application/x-ms-installer",
            @"application/vnd.apple.installer+xml", @"application/x-msi",
        ]];
    });
    NSString *clean = GustDownloadSanitizeFilename(name);
    NSString *extension = clean.pathExtension.lowercaseString;
    if (extension.length && [extensions containsObject:extension]) {
        return YES;
    }
    NSString *essence = [[[mimeType componentsSeparatedByString:@";"].firstObject
                          stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet] lowercaseString];
    return essence.length && [types containsObject:essence];
}

BOOL GustDownloadShouldHandleResponse(NSString *contentType, NSString *contentDisposition) {
    BOOL attachment = NO;
    if (contentDisposition.length) {
        GustDownloadFilenameFromContentDisposition(contentDisposition, &attachment);
        if (attachment) {
            return YES;
        }
    }
    NSString *essence = [[[contentType componentsSeparatedByString:@";"].firstObject
                          stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet] lowercaseString];
    if (essence.length == 0) {
        return NO;  // sniffing decides, as for any other unlabeled response
    }
    if ([essence hasPrefix:@"text/"] || [essence hasPrefix:@"image/"] || [essence hasSuffix:@"+xml"] ||
        [essence hasSuffix:@"+json"]) {
        return NO;
    }
    static NSSet<NSString *> *displayable;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        displayable = [NSSet setWithArray:@[
            @"application/xhtml+xml", @"application/xml", @"application/json", @"application/javascript",
            @"application/x-javascript", @"application/ecmascript", @"application/wasm",
        ]];
    });
    return ![displayable containsObject:essence];
}

// ===========================================================================
// Plain C wrappers
// ===========================================================================

static size_t CopyOut(NSString *text, char *out, size_t capacity) {
    if (out == NULL || capacity == 0) {
        return 0;
    }
    const char *utf8 = text.UTF8String ?: "";
    size_t length = strlen(utf8);
    if (length >= capacity) {
        length = capacity - 1;
        // Do not cut a multibyte sequence in half.
        while (length > 0 && ((uint8_t)utf8[length] & 0xC0) == 0x80) {
            length--;
        }
    }
    memcpy(out, utf8, length);
    out[length] = '\0';
    return length;
}

static NSString *StringFromC(const char *text) {
    return text ? ([NSString stringWithUTF8String:text] ?: @"") : @"";
}

size_t gust_download_sanitize_filename(const char *name, char *out, size_t capacity) {
    @autoreleasepool {
        return CopyOut(GustDownloadSanitizeFilename(StringFromC(name)), out, capacity);
    }
}

size_t gust_download_parse_content_disposition(const char *header, char *out, size_t capacity,
                                               int *is_attachment) {
    @autoreleasepool {
        BOOL attachment = NO;
        NSString *name = GustDownloadFilenameFromContentDisposition(StringFromC(header), &attachment);
        if (is_attachment) {
            *is_attachment = attachment;
        }
        return CopyOut(name ?: @"", out, capacity);
    }
}

int gust_download_is_dangerous(const char *filename, const char *mime_type) {
    @autoreleasepool {
        return GustDownloadIsDangerousFilename(StringFromC(filename), StringFromC(mime_type));
    }
}

int gust_download_should_handle_response(const char *content_type, const char *content_disposition) {
    @autoreleasepool {
        return GustDownloadShouldHandleResponse(StringFromC(content_type), StringFromC(content_disposition));
    }
}

// ===========================================================================
// Downloads
// ===========================================================================

#import <AppKit/AppKit.h>
#import <Security/Security.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <sys/xattr.h>
#include <time.h>
#include <unistd.h>

NSErrorDomain const GustDownloadErrorDomain = @"GustDownloadErrorDomain";

static const NSUInteger kDefaultMaxConcurrent = 4;
static const NSUInteger kMaxConcurrentLimit = 16;
static const uint64_t kDefaultMaxFileBytes = 16ULL * 1024 * 1024 * 1024;
static const NSUInteger kMaxOpenDownloads = 100;     // queued + running + paused
static const NSUInteger kMaxListedDownloads = 1000;  // including history
static const NSUInteger kMaxRedirects = 10;
static const NSUInteger kMaxURLLength = 8192;
static const double kProgressInterval = 0.25;

// Segmented downloading (see docs/DOWNLOADS.md, "Segmented downloads").
static const uint64_t kDefaultSegmentThreshold = 8ULL * 1024 * 1024;
static const uint64_t kDefaultMinSegmentBytes = 1ULL * 1024 * 1024;
static const NSUInteger kDefaultMaxSegmentConnections = 8;
static const NSUInteger kMaxSegmentConnectionsLimit = 8;
static const NSUInteger kDefaultMaxConnectionsPerHost = 6;
static const NSUInteger kMaxConnectionsPerHostLimit = 16;
static const NSUInteger kMaxSegments = 64;            // pieces kept per download (merged when done)
static const NSUInteger kMaxSegmentFailures = 6;      // consecutive attempts without progress
static const double kSegmentBackoffBase = 0.4;        // seconds; doubles per failure
static const double kSegmentBackoffCap = 8.0;
static const double kRetryAfterCap = 30.0;
static const double kSegmentSaveInterval = 2.0;       // how often segment positions are persisted
static const int64_t kSegmentAlignment = 4096;

static double MonotonicNow(void) {
    return (double)clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1e9;
}

static NSString *PartialPath(NSString *directory, NSString *filename) {
    return [directory stringByAppendingPathComponent:[filename stringByAppendingString:@".download"]];
}

static NSError *DownloadError(NSString *message) {
    return [NSError errorWithDomain:GustDownloadErrorDomain
                               code:1
                           userInfo:@{NSLocalizedDescriptionKey: message}];
}

// "host:port" for counting connections per origin.
static NSString *HostKey(NSURL *url) {
    NSNumber *port = url.port;
    return [NSString stringWithFormat:@"%@:%ld", url.host.lowercaseString ?: @"", (long)(port ? port.integerValue : 443)];
}

static NSString *StateName(GustDownloadState state) {
    switch (state) {
        case GustDownloadStateQueued: return @"queued";
        case GustDownloadStateDownloading: return @"downloading";
        case GustDownloadStatePaused: return @"paused";
        case GustDownloadStateCompleted: return @"completed";
        case GustDownloadStateFailed: return @"failed";
        case GustDownloadStateCancelled: return @"cancelled";
    }
    return @"unknown";
}

static NSString *EventName(GustDownloadEventKind kind) {
    switch (kind) {
        case GustDownloadEventAdded: return @"added";
        case GustDownloadEventProgress: return @"progress";
        case GustDownloadEventStateChanged: return @"state";
        case GustDownloadEventRemoved: return @"removed";
    }
    return @"unknown";
}

// HTTPS only, absolute, no credentials, no whitespace or control characters.
static NSURL *ValidatedHTTPSURL(NSString *text, NSString **reason) {
    NSString *why = nil;
    NSURL *url = nil;
    if (text.length == 0) {
        why = @"The download URL is empty.";
    } else if (text.length > kMaxURLLength) {
        why = @"The download URL is too long.";
    } else if ([text rangeOfCharacterFromSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].location != NSNotFound ||
               [text rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound) {
        why = @"The download URL contains invalid characters.";
    } else {
        url = [NSURL URLWithString:text];
        if (url == nil || url.scheme == nil ||
            [url.scheme caseInsensitiveCompare:@"https"] != NSOrderedSame || url.host.length == 0) {
            why = @"Only absolute HTTPS URLs can be downloaded.";
            url = nil;
        } else if (url.user != nil || url.password != nil) {
            why = @"Download URLs with embedded credentials are not allowed.";
            url = nil;
        }
    }
    if (reason) {
        *reason = why;
    }
    return url;
}

// ---- File helpers ----------------------------------------------------------

static BOOL PathExists(NSString *path) {
    struct stat info;
    return lstat(path.fileSystemRepresentation, &info) == 0;
}

// Splits "archive.tar.gz" into "archive" and ".tar.gz" so numbering reads "archive (1).tar.gz".
static void SplitName(NSString *name, NSString **stem, NSString **extension) {
    NSRange dot = [name rangeOfString:@"." options:NSBackwardsSearch];
    if (dot.location == NSNotFound || dot.location == 0) {
        *stem = name;
        *extension = @"";
        return;
    }
    NSString *head = [name substringToIndex:dot.location];
    if ([head.lowercaseString hasSuffix:@".tar"] && head.length > 4) {
        dot.location = head.length - 4;
    }
    *stem = [name substringToIndex:dot.location];
    *extension = [name substringFromIndex:dot.location];
}

static NSString *NumberedName(NSString *name, NSUInteger number) {
    if (number == 0) {
        return name;
    }
    NSString *stem, *extension;
    SplitName(name, &stem, &extension);
    return [NSString stringWithFormat:@"%@ (%lu)%@", stem, (unsigned long)number, extension];
}

// Claims "<directory>/<name>.download" with O_EXCL, trying "name (1)", "name (2)", ...
// until neither the final name nor its partial exists. The exclusive create makes the
// claim atomic even against other processes, and nothing is ever overwritten.
static int ReservePartialFile(NSString *directory, NSString *name, NSString **chosen, NSString **failure) {
    NSError *error = nil;
    if (![[NSFileManager defaultManager] createDirectoryAtPath:directory
                                   withIntermediateDirectories:YES
                                                    attributes:@{NSFilePosixPermissions: @0755}
                                                         error:&error]) {
        *failure = [NSString stringWithFormat:@"Could not create the download folder: %@", error.localizedDescription];
        return -1;
    }
    BOOL isDirectory = NO;
    if (![[NSFileManager defaultManager] fileExistsAtPath:directory isDirectory:&isDirectory] || !isDirectory) {
        *failure = @"The download folder is not a folder.";
        return -1;
    }
    for (NSUInteger number = 0; number < 10000; number++) {
        NSString *candidate = NumberedName(name, number);
        if (PathExists([directory stringByAppendingPathComponent:candidate])) {
            continue;
        }
        int fd = open(PartialPath(directory, candidate).fileSystemRepresentation,
                      O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (fd >= 0) {
            *chosen = candidate;
            return fd;
        }
        if (errno != EEXIST) {
            *failure = [NSString stringWithFormat:@"Could not create the file: %s", strerror(errno)];
            return -1;
        }
    }
    *failure = @"Could not find an unused file name.";
    return -1;
}

static BOOL WriteFully(int fd, const void *bytes, size_t length, int *savedErrno) {
    const uint8_t *cursor = bytes;
    while (length > 0) {
        ssize_t written = write(fd, cursor, length);
        if (written < 0) {
            if (errno == EINTR) {
                continue;
            }
            *savedErrno = errno;
            return NO;
        }
        cursor += written;
        length -= (size_t)written;
    }
    return YES;
}

// Writes at an absolute offset (never moves the file position). Returns the bytes written,
// which is short only when `*savedErrno` is set.
static size_t PWriteFully(int fd, const void *bytes, size_t length, int64_t offset, int *savedErrno) {
    const uint8_t *cursor = bytes;
    size_t done = 0;
    while (done < length) {
        ssize_t written = pwrite(fd, cursor + done, length - done, (off_t)(offset + (int64_t)done));
        if (written < 0) {
            if (errno == EINTR) {
                continue;
            }
            *savedErrno = errno;
            break;
        }
        done += (size_t)written;
    }
    return done;
}

// Tags the file as downloaded from the web so Gatekeeper checks it on first open.
static BOOL ApplyQuarantine(NSString *path, NSURL *source) {
    NSURL *fileURL = [NSURL fileURLWithPath:path];
    // The documented LSQuarantine keys, spelled out so no extra framework is needed.
    NSMutableDictionary *properties = [@{
        @"LSQuarantineType": @"LSQuarantineTypeWebDownload",
        @"LSQuarantineAgentName": @"Gust",
        @"LSQuarantineTimeStamp": [NSDate date],
    } mutableCopy];
    if (source != nil) {
        properties[@"LSQuarantineDataURL"] = source;
    }
    NSError *error = nil;
    if (![fileURL setResourceValue:properties forKey:NSURLQuarantinePropertiesKey error:&error]) {
        // Fall back to the raw attribute: flags;hex timestamp;agent;UUID.
        NSString *value = [NSString stringWithFormat:@"0081;%llx;Gust;%@", (unsigned long long)time(NULL),
                           [[NSUUID UUID] UUIDString]];
        const char *bytes = value.UTF8String;
        if (setxattr(path.fileSystemRepresentation, "com.apple.quarantine", bytes, strlen(bytes), 0, 0) != 0) {
            return NO;
        }
    }
    return getxattr(path.fileSystemRepresentation, "com.apple.quarantine", NULL, 0, 0, 0) >= 0;
}

// Renames without ever replacing an existing file. Returns the name used.
static NSString *RenameWithoutOverwriting(NSString *directory, NSString *from, NSString *name, NSString **failure) {
    for (NSUInteger number = 0; number < 10000; number++) {
        NSString *candidate = NumberedName(name, number);
        NSString *to = [directory stringByAppendingPathComponent:candidate];
        if (renamex_np(from.fileSystemRepresentation, to.fileSystemRepresentation, RENAME_EXCL) == 0) {
            return candidate;
        }
        if (errno != EEXIST) {
            *failure = [NSString stringWithFormat:@"Could not finish the download: %s", strerror(errno)];
            return nil;
        }
    }
    *failure = @"Could not find an unused file name.";
    return nil;
}

static NSString *HeaderValue(NSHTTPURLResponse *response, NSString *name) {
    NSString *value = [response valueForHTTPHeaderField:name];
    return value.length ? value : nil;
}

// "bytes 100-199/200" or "bytes 100-199/*" or "bytes */200".
static BOOL ParseContentRange(NSString *header, int64_t *first, int64_t *last, int64_t *total) {
    *first = *last = *total = -1;
    const char *text = header.UTF8String;
    if (text == NULL) {
        return NO;
    }
    long long a = 0, b = 0, t = 0;
    char tail[8] = {0};
    if (sscanf(text, "bytes %lld-%lld/%lld", &a, &b, &t) == 3 && a >= 0 && b >= a && t > b) {
        *first = a;
        *last = b;
        *total = t;
        return YES;
    }
    if (sscanf(text, "bytes %lld-%lld/%1s", &a, &b, tail) == 3 && tail[0] == '*' && a >= 0 && b >= a) {
        *first = a;
        *last = b;
        return YES;
    }
    if (sscanf(text, "bytes */%lld", &t) == 1 && t >= 0) {
        *total = t;
        return YES;
    }
    return NO;
}

// ---- Segments --------------------------------------------------------------

// One byte range [start, end) of a segmented download. `pos` is the next byte to write, so
// [start, pos) is on disk and the invariant start <= pos <= end always holds. Only touched on the
// manager's queue.
@interface GustSegment : NSObject
@property(nonatomic) int64_t start;
@property(nonatomic) int64_t pos;
@property(nonatomic) int64_t end;
@property(nonatomic) int64_t requestedEnd;   // where the in-flight request stops; >= end after a steal
@property(nonatomic) int64_t attemptStart;   // pos when the in-flight request was made
@property(nonatomic, strong) NSURLSessionDataTask *task;
@property(nonatomic) BOOL ranged;            // the in-flight request carried a Range header
@property(nonatomic) BOOL responseChecked;   // the in-flight request's headers were accepted
@property(nonatomic) NSUInteger failures;    // consecutive attempts without progress
@property(nonatomic) double retryAt;         // monotonic seconds; 0 = launch now
@property(nonatomic) NSUInteger redirects;
- (BOOL)done;
- (int64_t)remaining;
@end

@implementation GustSegment
- (BOOL)done {
    return self.pos >= self.end;
}
- (int64_t)remaining {
    return self.end - self.pos;
}
@end

// ---- Items -----------------------------------------------------------------

@interface GustDownloadItem () {
@public
    GustSpeedMeter _meter;
}
@property(nonatomic, copy) NSString *identifier;
@property(nonatomic, copy) NSString *URLString;
@property(nonatomic, copy) NSString *directory;
@property(nonatomic, copy) NSString *filename;
@property(nonatomic) GustDownloadState state;
@property(nonatomic) int64_t receivedBytes;
@property(nonatomic) int64_t totalBytes;
@property(nonatomic) double bytesPerSecond;
@property(nonatomic) double etaSeconds;
@property(nonatomic) BOOL dangerous;
@property(nonatomic) BOOL quarantined;
@property(nonatomic) BOOL resumable;
@property(nonatomic, copy) NSString *error;
@property(nonatomic, copy) NSString *mimeType;
@property(nonatomic, copy) NSDate *createdAt;
@property(nonatomic, copy) NSDate *completedAt;
// Private bookkeeping, only touched on the manager's queue.
@property(nonatomic, strong) NSURLSessionDataTask *task;
@property(nonatomic) int fd;
@property(nonatomic) int64_t resumeOffset;
@property(nonatomic) double lastEmit;
@property(nonatomic, copy) NSString *requestedName;
@property(nonatomic, copy) NSString *validator;  // strong ETag or Last-Modified, for If-Range
@property(nonatomic, copy) NSString *pendingFailure;
@property(nonatomic) NSUInteger redirects;
@property(nonatomic) BOOL restarted;
// Segmented downloads. `segments` is nil for a single stream.
@property(nonatomic, strong) NSMutableArray<GustSegment *> *segments;
@property(nonatomic) BOOL segmentationDisabled;  // a server misbehaved; stay on one stream
@property(nonatomic) BOOL validatorIsStrongETag;
@property(nonatomic, copy) NSURL *effectiveURL;  // the URL after redirects, for range requests
@property(nonatomic) NSUInteger connectionTarget;
@property(nonatomic) NSUInteger epoch;           // bumped when tasks are torn down; stales retry timers
@property(nonatomic) NSUInteger connections;
@property(nonatomic) NSUInteger segmentCount;
@end

@implementation GustDownloadItem
- (instancetype)init {
    if ((self = [super init])) {
        _fd = -1;
        _totalBytes = -1;
        _etaSeconds = -1;
        gust_speed_reset(&_meter);
    }
    return self;
}

- (NSString *)destinationPath {
    return self.filename.length ? [self.directory stringByAppendingPathComponent:self.filename] : nil;
}

- (NSString *)partialPath {
    return self.filename.length ? PartialPath(self.directory, self.filename) : nil;
}

- (NSString *)stateName {
    return StateName(self.state);
}

- (id)copyWithZone:(NSZone *)zone {
    return self;  // snapshots are immutable by convention
}

- (NSDictionary<NSString *, id> *)dictionaryRepresentation {
    NSMutableDictionary *dictionary = [@{
        @"id": self.identifier ?: @"",
        @"url": self.URLString ?: @"",
        @"filename": self.filename ?: @"",
        @"state": self.stateName,
        @"receivedBytes": @(self.receivedBytes),
        @"totalBytes": @(self.totalBytes),
        @"bytesPerSecond": @(self.bytesPerSecond),
        @"etaSeconds": @(self.etaSeconds),
        @"dangerous": @(self.dangerous),
        @"quarantined": @(self.quarantined),
        @"resumable": @(self.resumable),
        @"mimeType": self.mimeType ?: @"",
        @"createdAt": @(self.createdAt.timeIntervalSince1970),
        @"connections": @(self.connections),
        @"segments": @(self.segmentCount),
    } mutableCopy];
    if (self.destinationPath) {
        dictionary[@"path"] = self.destinationPath;
    }
    if (self.error.length) {
        dictionary[@"error"] = self.error;
    }
    if (self.completedAt) {
        dictionary[@"completedAt"] = @(self.completedAt.timeIntervalSince1970);
    }
    return dictionary;
}

// A copy with speed and ETA evaluated at `now`.
- (GustDownloadItem *)snapshotAt:(double)now {
    GustDownloadItem *copy = [GustDownloadItem new];
    copy.identifier = self.identifier;
    copy.URLString = self.URLString;
    copy.directory = self.directory;
    copy.filename = self.filename;
    copy.state = self.state;
    copy.receivedBytes = self.receivedBytes;
    copy.totalBytes = self.totalBytes;
    copy.dangerous = self.dangerous;
    copy.quarantined = self.quarantined;
    copy.resumable = self.resumable;
    copy.error = self.error;
    copy.mimeType = self.mimeType;
    copy.createdAt = self.createdAt;
    copy.completedAt = self.completedAt;
    copy.segmentCount = self.segments.count;
    if (self.state == GustDownloadStateDownloading) {
        NSUInteger live = self.task != nil ? 1 : 0;
        for (GustSegment *segment in self.segments) {
            live += segment.task != nil && !segment.done;
        }
        copy.connections = live;
    }
    if (self.state == GustDownloadStateDownloading) {
        copy.bytesPerSecond = gust_speed_bytes_per_second(&_meter, now);
        copy.etaSeconds = self.totalBytes >= 0 && self.receivedBytes <= self.totalBytes
            ? gust_speed_eta_seconds(&_meter, now, (uint64_t)(self.totalBytes - self.receivedBytes))
            : -1;
    }
    return copy;
}
@end

// ---- Manager ---------------------------------------------------------------

static void *const kManagerQueueKey = (void *)&kManagerQueueKey;

@interface GustDownloadManager () <NSURLSessionDataDelegate>
@end

@implementation GustDownloadManager {
    dispatch_queue_t _queue;  // serializes all state and all NSURLSession callbacks
    NSOperationQueue *_operations;
    NSURLSession *_session;
    NSMutableArray<GustDownloadItem *> *_items;
    NSMutableDictionary<NSNumber *, GustDownloadItem *> *_tasks;
    dispatch_queue_t _callbackQueue;
    NSString *_stateFile;
    BOOL _saveScheduled;
    dispatch_source_t _ticker;
    BOOL _invalidated;
    dispatch_queue_t _ioQueue;  // fsync and state-file writes, off the manager queue
    NSMutableDictionary<NSNumber *, NSString *> *_taskHosts;
    NSMutableDictionary<NSString *, NSNumber *> *_hostLoad;  // live tasks per "host:port"
    uint64_t _segmentThreshold;
    uint64_t _minSegmentBytes;
    NSUInteger _maxSegmentConnections;
    NSUInteger _maxConnectionsPerHost;
    double _lastSegmentSave;
    double _retryDelayScale;
    uint64_t _metricsRequests;
    uint64_t _metricsReused;
    NSString *_metricsProtocol;
}

+ (GustDownloadManager *)sharedManager {
    static GustDownloadManager *shared;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSString *support = [NSSearchPathForDirectoriesInDomains(NSApplicationSupportDirectory, NSUserDomainMask, YES) firstObject]
            ?: [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Application Support"];
        NSString *state = [[support stringByAppendingPathComponent:@"Gust"] stringByAppendingPathComponent:@"downloads.json"];
        // Testing knob: GUST_DOWNLOAD_DIR (an absolute path) saves into that folder instead of
        // ~/Downloads and keeps the list beside it, so a scripted run never touches the real
        // list. GUST_DOWNLOAD_STATE overrides where the list goes.
        NSDictionary<NSString *, NSString *> *environment = NSProcessInfo.processInfo.environment;
        NSString *directory = environment[@"GUST_DOWNLOAD_DIR"];
        if (directory.length && directory.isAbsolutePath) {
            state = environment[@"GUST_DOWNLOAD_STATE"].length
                ? environment[@"GUST_DOWNLOAD_STATE"]
                : [directory stringByAppendingPathComponent:@".gust-downloads.json"];
        } else {
            directory = nil;
        }
        shared = [[GustDownloadManager alloc] initWithDirectory:directory
                                                      stateFile:state
                                                  maxConcurrent:kDefaultMaxConcurrent
                                                   maxFileBytes:kDefaultMaxFileBytes
                                                  callbackQueue:nil];
    });
    return shared;
}

- (instancetype)initWithDirectory:(NSString *)directory
                        stateFile:(NSString *)stateFile
                    maxConcurrent:(NSUInteger)maxConcurrent
                     maxFileBytes:(uint64_t)maxFileBytes
                    callbackQueue:(dispatch_queue_t)callbackQueue {
    if ((self = [super init])) {
        NSString *folder = directory.length
            ? directory
            : ([NSSearchPathForDirectoriesInDomains(NSDownloadsDirectory, NSUserDomainMask, YES) firstObject]
               ?: [NSHomeDirectory() stringByAppendingPathComponent:@"Downloads"]);
        _directory = [folder stringByStandardizingPath];
        _maxConcurrent = MIN(MAX(maxConcurrent ?: kDefaultMaxConcurrent, 1), kMaxConcurrentLimit);
        _maxFileBytes = maxFileBytes ?: kDefaultMaxFileBytes;
        _stateFile = [stateFile copy];
        _callbackQueue = callbackQueue ?: dispatch_get_main_queue();
        _items = [NSMutableArray array];
        _tasks = [NSMutableDictionary dictionary];
        _taskHosts = [NSMutableDictionary dictionary];
        _hostLoad = [NSMutableDictionary dictionary];
        _segmentThreshold = kDefaultSegmentThreshold;
        _minSegmentBytes = kDefaultMinSegmentBytes;
        _maxSegmentConnections = kDefaultMaxSegmentConnections;
        _maxConnectionsPerHost = kDefaultMaxConnectionsPerHost;
        _metricsProtocol = @"";
        _retryDelayScale = 1.0;
        _ioQueue = dispatch_queue_create("dev.gust.downloads.io", DISPATCH_QUEUE_SERIAL);
        _queue = dispatch_queue_create("dev.gust.downloads", DISPATCH_QUEUE_SERIAL);
        dispatch_queue_set_specific(_queue, kManagerQueueKey, (__bridge void *)self, NULL);
        _operations = [NSOperationQueue new];
        _operations.maxConcurrentOperationCount = 1;
        _operations.underlyingQueue = _queue;

        NSURLSessionConfiguration *configuration = [NSURLSessionConfiguration ephemeralSessionConfiguration];
        configuration.timeoutIntervalForRequest = 30;  // idle time between packets
        configuration.timeoutIntervalForResource = 7 * 24 * 3600;
        // Offline at launch or mid-transfer: wait for the network instead of failing at once. The
        // 30 second idle timeout only runs while a connection exists, so a laptop that sleeps does
        // not turn every download into a failure.
        configuration.waitsForConnectivity = YES;
        // Segments of one download, plus the first connection of each concurrent download, all share
        // one session; our own per-host accounting (maxPerHost) is the real politeness limit, so the
        // session must not queue anything below it. HTTP/2 hosts multiplex these onto one connection.
        configuration.HTTPMaximumConnectionsPerHost = (NSInteger)(kMaxConnectionsPerHostLimit + kMaxConcurrentLimit);
        configuration.allowsConstrainedNetworkAccess = YES;
        configuration.requestCachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
        configuration.URLCache = nil;
        configuration.HTTPCookieStorage = nil;
        configuration.HTTPShouldSetCookies = NO;
        configuration.URLCredentialStorage = nil;
        _session = [NSURLSession sessionWithConfiguration:configuration delegate:self delegateQueue:_operations];
        [self loadStateLocked];
    }
    return self;
}

- (void)configureSegmentsWithThreshold:(uint64_t)threshold
                       minSegmentBytes:(uint64_t)minSegmentBytes
                        maxConnections:(NSUInteger)maxConnections
                            maxPerHost:(NSUInteger)maxPerHost {
    [self sync:^{
        self->_segmentThreshold = MAX(threshold, (uint64_t)1);
        self->_minSegmentBytes = MAX(minSegmentBytes, (uint64_t)kSegmentAlignment);
        self->_maxSegmentConnections = MIN(MAX(maxConnections, (NSUInteger)1), kMaxSegmentConnectionsLimit);
        self->_maxConnectionsPerHost = MIN(MAX(maxPerHost, (NSUInteger)1), kMaxConnectionsPerHostLimit);
    }];
}

- (void)setRetryDelayScale:(double)scale {
    [self sync:^{
        self->_retryDelayScale = scale > 0 && scale <= 1 ? scale : 1.0;
    }];
}

- (NSDictionary<NSString *, id> *)connectionStatistics {
    __block NSDictionary *result;
    [self sync:^{
        result = @{@"requests": @(self->_metricsRequests),
                   @"reused": @(self->_metricsReused),
                   @"protocol": self->_metricsProtocol ?: @""};
    }];
    return result;
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didFinishCollectingMetrics:(NSURLSessionTaskMetrics *)metrics {
    NSURLSessionTaskTransactionMetrics *last = metrics.transactionMetrics.lastObject;
    if (last == nil) {
        return;
    }
    _metricsRequests++;
    _metricsReused += last.reusedConnection;
    if (last.networkProtocolName.length) {
        _metricsProtocol = [last.networkProtocolName copy];
    }
}

// Runs on the manager queue, or inline when already there.
- (void)sync:(void (^)(void))block {
    if (dispatch_get_specific(kManagerQueueKey) == (__bridge void *)self) {
        block();
    } else {
        dispatch_sync(_queue, block);
    }
}

- (NSArray<GustDownloadItem *> *)downloads {
    __block NSArray *result;
    [self sync:^{
        double now = MonotonicNow();
        NSMutableArray *snapshots = [NSMutableArray arrayWithCapacity:self->_items.count];
        for (GustDownloadItem *item in self->_items) {
            [snapshots addObject:[item snapshotAt:now]];
        }
        result = snapshots;
    }];
    return result;
}

- (GustDownloadItem *)downloadWithIdentifier:(NSString *)identifier {
    __block GustDownloadItem *result;
    [self sync:^{
        result = [[self itemLocked:identifier] snapshotAt:MonotonicNow()];
    }];
    return result;
}

- (GustDownloadItem *)itemLocked:(NSString *)identifier {
    for (GustDownloadItem *item in _items) {
        if ([item.identifier isEqualToString:identifier]) {
            return item;
        }
    }
    return nil;
}

// ---- Events ----------------------------------------------------------------

- (void)emitLocked:(GustDownloadItem *)item kind:(GustDownloadEventKind)kind {
    GustDownloadItem *snapshot = [item snapshotAt:MonotonicNow()];
    item.lastEmit = MonotonicNow();
    GustDownloadEventHandler handler = self.eventHandler;
    __weak id<GustDownloadManagerDelegate> delegate = self.delegate;
    if (handler == nil && delegate == nil) {
        return;
    }
    dispatch_async(_callbackQueue, ^{
        if (handler) {
            handler(snapshot, kind);
        }
        id<GustDownloadManagerDelegate> strongDelegate = delegate;
        if ([strongDelegate respondsToSelector:@selector(downloadManager:didUpdateDownload:kind:)]) {
            [strongDelegate downloadManager:self didUpdateDownload:snapshot kind:kind];
        }
    });
}

// Something other than progress changed: tell listeners, persist, and fill free slots.
- (void)changedLocked:(GustDownloadItem *)item {
    [self emitLocked:item kind:GustDownloadEventStateChanged];
    [self saveLocked];
    [self scheduleLocked];
}

- (void)updateTickerLocked {
    BOOL needed = NO;
    for (GustDownloadItem *item in _items) {
        needed |= item.state == GustDownloadStateDownloading;
    }
    if (needed && _ticker == nil && !_invalidated) {
        _ticker = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, _queue);
        dispatch_source_set_timer(_ticker, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), NSEC_PER_SEC,
                                  NSEC_PER_SEC / 10);
        __weak GustDownloadManager *weakSelf = self;
        dispatch_source_set_event_handler(_ticker, ^{
            // Keeps speed and ETA fresh, and lets a stalled transfer decay to 0 B/s.
            GustDownloadManager *strongSelf = weakSelf;
            if (strongSelf == nil) {
                return;
            }
            BOOL segmented = NO;
            for (GustDownloadItem *item in strongSelf->_items) {
                if (item.state == GustDownloadStateDownloading) {
                    [strongSelf emitLocked:item kind:GustDownloadEventProgress];
                    segmented |= item.segments != nil;
                }
            }
            // Piece positions change without any state change, so they are saved on a timer: a
            // crash then loses at most a couple of seconds of each connection's work.
            double now = MonotonicNow();
            if (segmented && now - strongSelf->_lastSegmentSave >= kSegmentSaveInterval) {
                strongSelf->_lastSegmentSave = now;
                [strongSelf saveLocked];
            }
        });
        dispatch_resume(_ticker);
    } else if (!needed && _ticker != nil) {
        dispatch_source_cancel(_ticker);
        _ticker = nil;
    }
}

// ---- Starting --------------------------------------------------------------

- (GustDownloadItem *)startDownloadWithURL:(NSString *)URLString
                             suggestedName:(NSString *)suggestedName
                                     error:(NSError **)error {
    NSString *reason = nil;
    NSURL *url = ValidatedHTTPSURL(URLString, &reason);
    if (url == nil) {
        if (error) {
            *error = DownloadError(reason);
        }
        return nil;
    }
    __block GustDownloadItem *snapshot = nil;
    __block NSString *failure = nil;
    [self sync:^{
        if (self->_invalidated) {
            failure = @"The downloads manager is shut down.";
            return;
        }
        NSUInteger open = 0;
        for (GustDownloadItem *existing in self->_items) {
            open += existing.state == GustDownloadStateQueued || existing.state == GustDownloadStateDownloading ||
                    existing.state == GustDownloadStatePaused;
        }
        if (open >= kMaxOpenDownloads) {
            failure = @"Too many downloads are in progress. Finish or cancel some first.";
            return;
        }
        GustDownloadItem *item = [GustDownloadItem new];
        item.identifier = [[NSUUID UUID] UUIDString];
        item.URLString = url.absoluteString;
        item.directory = self->_directory;
        item.filename = @"";
        item.state = GustDownloadStateQueued;
        item.createdAt = [NSDate date];
        item.requestedName = suggestedName.length ? GustDownloadSanitizeFilename(suggestedName) : nil;
        [self->_items addObject:item];
        [self trimHistoryLocked];
        [self emitLocked:item kind:GustDownloadEventAdded];
        [self saveLocked];
        [self scheduleLocked];
        snapshot = [item snapshotAt:MonotonicNow()];
    }];
    if (snapshot == nil && error) {
        *error = DownloadError(failure ?: @"The download could not be started.");
    }
    return snapshot;
}

// Drops the oldest finished entries (never their files) once the list is too long.
- (void)trimHistoryLocked {
    NSUInteger index = 0;
    while (_items.count > kMaxListedDownloads && index < _items.count) {
        GustDownloadItem *item = _items[index];
        if (item.state == GustDownloadStateCompleted || item.state == GustDownloadStateFailed ||
            item.state == GustDownloadStateCancelled) {
            [_items removeObjectAtIndex:index];
            [self emitLocked:item kind:GustDownloadEventRemoved];
        } else {
            index++;
        }
    }
}

// Starts queued downloads while there are free slots.
- (void)scheduleLocked {
    if (_invalidated) {
        return;
    }
    NSUInteger active = 0;
    for (GustDownloadItem *item in _items) {
        active += item.state == GustDownloadStateDownloading;
    }
    for (GustDownloadItem *item in [_items copy]) {
        if (active >= _maxConcurrent) {
            break;
        }
        if (item.state == GustDownloadStateQueued) {
            [self launchLocked:item];
            if (item.state == GustDownloadStateDownloading) {
                active++;
            }
        }
    }
    [self fillAllLocked];  // a freed slot or connection may let a segmented download grow
    [self updateTickerLocked];
}

- (void)launchLocked:(GustDownloadItem *)item {
    NSURL *url = [NSURL URLWithString:item.URLString];
    if (url == nil) {
        [self failLocked:item message:@"The download URL is invalid." discardPartial:NO];
        return;
    }
    if (item.segments.count > 0 && !item.segmentationDisabled && [self launchSegmentedResumeLocked:item]) {
        return;
    }
    NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url
                                                          cachePolicy:NSURLRequestReloadIgnoringLocalCacheData
                                                      timeoutInterval:30];
    // Raw bytes only: a decoded body would not match Content-Length or Range offsets.
    [request setValue:@"identity" forHTTPHeaderField:@"Accept-Encoding"];

    item.resumeOffset = 0;
    item.pendingFailure = nil;
    item.redirects = 0;
    item.error = nil;
    item.state = GustDownloadStateDownloading;
    if (item.filename.length) {
        // A partial file from an earlier attempt: continue it only when the server can prove
        // the content is unchanged (strong validator); otherwise start over.
        struct stat info;
        NSString *partial = item.partialPath;
        if (lstat(partial.fileSystemRepresentation, &info) == 0 && S_ISREG(info.st_mode) && info.st_size > 0 &&
            item.validator.length) {
            item.resumeOffset = info.st_size;
            item.receivedBytes = info.st_size;
            [request setValue:[NSString stringWithFormat:@"bytes=%lld-", (long long)info.st_size]
                forHTTPHeaderField:@"Range"];
            [request setValue:item.validator forHTTPHeaderField:@"If-Range"];
        } else {
            [self discardPartialLocked:item];
        }
    }
    if (item.resumeOffset == 0) {
        item.receivedBytes = 0;
        item.totalBytes = -1;
    }
    gust_speed_reset(&item->_meter);
    gust_speed_record(&item->_meter, MonotonicNow(), (uint64_t)item.receivedBytes);

    NSURLSessionDataTask *task = [_session dataTaskWithRequest:request];
    item.task = task;
    [self registerTaskLocked:task item:item];
    [task resume];
    [self emitLocked:item kind:GustDownloadEventStateChanged];
    [self saveLocked];
}

// ---- Task and host bookkeeping ---------------------------------------------

- (void)registerTaskLocked:(NSURLSessionTask *)task item:(GustDownloadItem *)item {
    NSNumber *key = @(task.taskIdentifier);
    NSString *host = HostKey(task.originalRequest.URL);
    _tasks[key] = item;
    _taskHosts[key] = host;
    _hostLoad[host] = @(_hostLoad[host].unsignedIntegerValue + 1);
}

// Idempotent. Frees the connection's slot in the per-host count.
- (void)forgetTaskLocked:(NSURLSessionTask *)task {
    NSNumber *key = @(task.taskIdentifier);
    if (_tasks[key] == nil) {
        return;
    }
    [_tasks removeObjectForKey:key];
    NSString *host = _taskHosts[key];
    [_taskHosts removeObjectForKey:key];
    if (host != nil) {
        NSUInteger load = _hostLoad[host].unsignedIntegerValue;
        if (load <= 1) {
            [_hostLoad removeObjectForKey:host];
        } else {
            _hostLoad[host] = @(load - 1);
        }
    }
}

// Forgets the partial file and the name chosen for it.
- (void)discardPartialLocked:(GustDownloadItem *)item {
    [self closeFileLocked:item];
    if (item.filename.length) {
        unlink(item.partialPath.fileSystemRepresentation);
    }
    item.filename = @"";
    item.receivedBytes = 0;
    item.totalBytes = -1;
    item.validator = nil;
    item.validatorIsStrongETag = NO;
    item.resumable = NO;
    item.segments = nil;
    item.segmentationDisabled = NO;
    item.effectiveURL = nil;
}

- (void)closeFileLocked:(GustDownloadItem *)item {
    if (item.fd >= 0) {
        // A segmented file is saved with its positions, so the bytes must be on disk first.
        [self flushFileLocked:item];
        close(item.fd);
        item.fd = -1;
    }
}

// Queues an fsync on the I/O queue (through a duplicate descriptor, so the manager queue never
// waits for the disk). State writes go through the same queue, which orders them after it.
- (void)flushFileLocked:(GustDownloadItem *)item {
    if (item.fd < 0 || item.segments == nil) {
        return;
    }
    int duplicate = dup(item.fd);
    if (duplicate >= 0) {
        dispatch_async(_ioQueue, ^{
            fsync(duplicate);
            close(duplicate);
        });
    }
}

// Cancels every network task of the item and ignores whatever they still deliver.
- (void)stopTaskLocked:(GustDownloadItem *)item {
    item.epoch++;  // pending retry timers become stale
    if (item.task != nil) {
        [self forgetTaskLocked:item.task];
        [item.task cancel];
        item.task = nil;
    }
    for (GustSegment *segment in item.segments) {
        if (segment.task != nil) {
            [self forgetTaskLocked:segment.task];
            [segment.task cancel];
            segment.task = nil;
        }
        segment.responseChecked = NO;
    }
}

// ---- Terminal transitions --------------------------------------------------

- (void)failLocked:(GustDownloadItem *)item message:(NSString *)message discardPartial:(BOOL)discard {
    [self stopTaskLocked:item];
    [self closeFileLocked:item];
    if (discard) {
        [self discardPartialLocked:item];
    }
    item.state = GustDownloadStateFailed;
    item.error = message;
    [self changedLocked:item];
}

- (void)finishLocked:(GustDownloadItem *)item {
    NSString *partial = item.partialPath;
    if (item.fd >= 0) {
        fsync(item.fd);
        // The partial file was created private (0600); a finished file is a normal user file.
        fchmod(item.fd, 0644);
    }
    [self closeFileLocked:item];
    if (item.totalBytes < 0) {
        item.totalBytes = item.receivedBytes;
    }
    // Quarantine before the final name exists so the file is never visible unmarked.
    item.quarantined = ApplyQuarantine(partial, [NSURL URLWithString:item.URLString]);
    NSString *failure = nil;
    NSString *finalName = RenameWithoutOverwriting(item.directory, partial, item.filename, &failure);
    if (finalName == nil) {
        item.state = GustDownloadStateFailed;
        item.error = failure;
        [self changedLocked:item];
        return;
    }
    item.filename = finalName;
    item.state = GustDownloadStateCompleted;
    item.completedAt = [NSDate date];
    item.resumable = NO;
    item.error = nil;
    [self changedLocked:item];
}

// ---- NSURLSession delegate (runs on _queue) --------------------------------

- (void)URLSession:(NSURLSession *)session
                          task:(NSURLSessionTask *)task
    willPerformHTTPRedirection:(NSHTTPURLResponse *)response
                    newRequest:(NSURLRequest *)request
             completionHandler:(void (^)(NSURLRequest *))completionHandler {
    GustDownloadItem *item = _tasks[@(task.taskIdentifier)];
    GustSegment *segment = [self segmentForTask:task item:item];
    if (item == nil || (item.task != task && segment == nil)) {
        completionHandler(nil);
        return;
    }
    NSURL *target = request.URL;
    if (target == nil || [target.scheme caseInsensitiveCompare:@"https"] != NSOrderedSame || target.host.length == 0 ||
        target.user != nil || target.password != nil) {
        item.pendingFailure = @"The server redirected to a URL that is not HTTPS.";
        completionHandler(nil);
    } else if (segment != nil ? ++segment.redirects > kMaxRedirects : ++item.redirects > kMaxRedirects) {
        item.pendingFailure = @"Too many redirects.";
        completionHandler(nil);
    } else {
        // Keep Range and If-Range across the redirect; Foundation preserves custom headers.
        completionHandler(request);
    }
}

- (void)URLSession:(NSURLSession *)session
              dataTask:(NSURLSessionDataTask *)dataTask
    didReceiveResponse:(NSURLResponse *)response
     completionHandler:(void (^)(NSURLSessionResponseDisposition))completionHandler {
    GustDownloadItem *item = _tasks[@(dataTask.taskIdentifier)];
    GustSegment *segment = [self segmentForTask:dataTask item:item];
    if (segment != nil) {
        [self segmentResponseLocked:item segment:segment response:response completionHandler:completionHandler];
        return;
    }
    if (item == nil || item.task != dataTask || item.state != GustDownloadStateDownloading) {
        completionHandler(NSURLSessionResponseCancel);
        return;
    }
    NSString *problem = [self acceptResponseLocked:item response:response];
    if (problem == nil) {
        completionHandler(NSURLSessionResponseAllow);
        [self considerSegmentingLocked:item response:(NSHTTPURLResponse *)response];
        [self emitLocked:item kind:GustDownloadEventStateChanged];
        [self saveLocked];
        return;
    }
    completionHandler(NSURLSessionResponseCancel);
    if (item.task == dataTask && item.state == GustDownloadStateDownloading) {
        // An empty problem means the response was handled by a restart or an early finish.
        if (problem.length) {
            [self failLocked:item message:problem discardPartial:YES];
        }
    }
}

// Validates headers, picks the file name and opens the partial file. Returns nil when the
// body should be streamed, a message to fail with, or @"" when the response was handled
// here (the download restarted or finished).
- (NSString *)acceptResponseLocked:(GustDownloadItem *)item response:(NSURLResponse *)rawResponse {
    NSHTTPURLResponse *response = [rawResponse isKindOfClass:NSHTTPURLResponse.class] ? (NSHTTPURLResponse *)rawResponse : nil;
    if (item.pendingFailure) {
        return item.pendingFailure;
    }
    if (response == nil || response.URL == nil || [response.URL.scheme caseInsensitiveCompare:@"https"] != NSOrderedSame) {
        return @"The server did not answer with an HTTPS response.";
    }
    NSInteger status = response.statusCode;
    int64_t first = -1, last = -1, rangeTotal = -1;

    if (status == 416 && item.resumeOffset > 0) {
        // The saved offset is past the end. If it is exactly the length, the file is whole.
        ParseContentRange(HeaderValue(response, @"Content-Range"), &first, &last, &rangeTotal);
        [self stopTaskLocked:item];
        if (rangeTotal == item.resumeOffset) {
            item.totalBytes = rangeTotal;
            item.receivedBytes = rangeTotal;
            [self reopenPartialForAppendLocked:item truncate:NO];
            [self finishLocked:item];
        } else if (!item.restarted) {
            item.restarted = YES;
            [self discardPartialLocked:item];
            item.state = GustDownloadStateQueued;
            [self launchLocked:item];
        } else {
            return @"The server rejected the resume request.";
        }
        return @"";
    }
    if (status != 200 && status != 206) {
        return [NSString stringWithFormat:@"The server answered HTTP %ld.", (long)status];
    }

    BOOL resuming = item.resumeOffset > 0;
    int64_t total = -1;
    if (status == 206) {
        if (!resuming) {
            return @"The server sent a partial response that was not requested.";
        }
        if (!ParseContentRange(HeaderValue(response, @"Content-Range"), &first, &last, &rangeTotal) ||
            first != item.resumeOffset) {
            return @"The server resumed from the wrong position.";
        }
        total = rangeTotal;
    } else {
        total = response.expectedContentLength >= 0 ? response.expectedContentLength : -1;
        if (resuming) {
            // The server ignored Range (or the file changed): start over from the first byte.
            item.resumeOffset = 0;
            item.receivedBytes = 0;
        }
    }

    NSString *etag = HeaderValue(response, @"ETag");
    NSString *modified = HeaderValue(response, @"Last-Modified");
    if (etag != nil && ![etag hasPrefix:@"W/"]) {
        item.validator = etag;
        item.validatorIsStrongETag = YES;
    } else if (modified != nil) {
        item.validator = modified;
        item.validatorIsStrongETag = NO;
    } else if (status == 200) {
        item.validator = nil;
        item.validatorIsStrongETag = NO;
    }
    NSString *ranges = HeaderValue(response, @"Accept-Ranges");
    // (Messaging nil returns 0, which is NSOrderedSame, so a missing header needs its own check.)
    item.resumable = item.validator.length > 0 &&
                     (status == 206 || (ranges != nil && [ranges caseInsensitiveCompare:@"bytes"] == NSOrderedSame));

    NSString *mime = [[response.MIMEType ?: @"" lowercaseString] copy];
    item.mimeType = mime;
    if (total >= 0 && (uint64_t)total > _maxFileBytes) {
        return [NSString stringWithFormat:@"The file is larger than the %@ limit.",
                [NSByteCountFormatter stringFromByteCount:(long long)_maxFileBytes countStyle:NSByteCountFormatterCountStyleFile]];
    }
    item.totalBytes = total;

    // Free space check, with the bytes already on disk subtracted.
    if (total >= 0) {
        NSNumber *available = nil;
        [[NSURL fileURLWithPath:item.directory] getResourceValue:&available
                                                          forKey:NSURLVolumeAvailableCapacityForImportantUsageKey
                                                           error:NULL];
        int64_t needed = total - item.resumeOffset;
        if (available != nil && needed > available.longLongValue) {
            return @"There is not enough free disk space for this file.";
        }
    }

    if (item.filename.length == 0 || item.fd < 0) {
        if (item.filename.length == 0) {
            NSString *name = GustDownloadFilenameFromContentDisposition(HeaderValue(response, @"Content-Disposition"), NULL);
            if (name.length == 0) {
                name = item.requestedName;
            }
            if (name.length == 0) {
                name = response.URL.lastPathComponent;
            }
            NSString *clean = GustDownloadSanitizeFilename(name);
            NSString *chosen = nil, *failure = nil;
            int fd = ReservePartialFile(item.directory, clean, &chosen, &failure);
            if (fd < 0) {
                return failure;
            }
            item.fd = fd;
            item.filename = chosen;
            item.dangerous = GustDownloadIsDangerousFilename(chosen, mime);
        } else if (![self reopenPartialForAppendLocked:item truncate:item.resumeOffset == 0]) {
            return @"The partial file could not be reopened.";
        }
    }
    item.error = nil;
    return nil;
}

// Reopens an existing partial file after a pause, failure or relaunch.
- (BOOL)reopenPartialForAppendLocked:(GustDownloadItem *)item truncate:(BOOL)truncate {
    [self closeFileLocked:item];
    int flags = O_WRONLY | O_NOFOLLOW | O_CLOEXEC | (truncate ? O_TRUNC : 0);
    int fd = open(item.partialPath.fileSystemRepresentation, flags);
    if (fd < 0) {
        return NO;
    }
    if (!truncate) {
        struct stat info;
        if (fstat(fd, &info) != 0 || !S_ISREG(info.st_mode) || (int64_t)info.st_size < item.resumeOffset) {
            close(fd);
            return NO;
        }
        // Anything past the offset was never acknowledged; drop it.
        if (ftruncate(fd, item.resumeOffset) != 0 || lseek(fd, item.resumeOffset, SEEK_SET) < 0) {
            close(fd);
            return NO;
        }
    }
    item.fd = fd;
    return YES;
}

- (void)URLSession:(NSURLSession *)session dataTask:(NSURLSessionDataTask *)dataTask didReceiveData:(NSData *)data {
    GustDownloadItem *item = _tasks[@(dataTask.taskIdentifier)];
    GustSegment *segment = [self segmentForTask:dataTask item:item];
    if (segment != nil) {
        [self segmentDataLocked:item segment:segment data:data];
        return;
    }
    if (item == nil || item.task != dataTask || item.fd < 0 || item.state != GustDownloadStateDownloading) {
        return;
    }
    __block int savedErrno = 0;
    __block BOOL ok = YES;
    [data enumerateByteRangesUsingBlock:^(const void *bytes, NSRange range, BOOL *stop) {
        if (!WriteFully(item.fd, bytes, range.length, &savedErrno)) {
            ok = NO;
            *stop = YES;
        }
    }];
    if (!ok) {
        // Keep what was written: a freed disk lets the user resume.
        [self failLocked:item
                 message:[NSString stringWithFormat:@"Could not write to disk: %s", strerror(savedErrno)]
          discardPartial:NO];
        return;
    }
    item.receivedBytes += (int64_t)data.length;
    if ((uint64_t)item.receivedBytes > _maxFileBytes) {
        [self failLocked:item message:@"The file is larger than the allowed limit." discardPartial:YES];
        return;
    }
    if (item.totalBytes >= 0 && item.receivedBytes > item.totalBytes) {
        [self failLocked:item message:@"The server sent more data than it announced." discardPartial:YES];
        return;
    }
    double now = MonotonicNow();
    gust_speed_record(&item->_meter, now, (uint64_t)item.receivedBytes);
    if (now - item.lastEmit >= kProgressInterval) {
        [self emitLocked:item kind:GustDownloadEventProgress];
    }
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didCompleteWithError:(NSError *)error {
    GustDownloadItem *item = _tasks[@(task.taskIdentifier)];
    GustSegment *segment = [self segmentForTask:task item:item];
    if (segment != nil) {
        [self segmentCompletedTaskLocked:item segment:segment task:task error:error];
        return;
    }
    if (item == nil || item.task != task) {
        return;  // stale: a paused, cancelled or replaced task
    }
    [self forgetTaskLocked:task];
    item.task = nil;
    if (item.state != GustDownloadStateDownloading) {
        return;
    }
    if (item.pendingFailure != nil) {
        [self failLocked:item message:item.pendingFailure discardPartial:YES];
    } else if (error != nil) {
        [self failLocked:item message:error.localizedDescription discardPartial:NO];
    } else if (item.fd < 0) {
        [self failLocked:item message:@"The request ended before the server answered." discardPartial:NO];
    } else if (item.totalBytes >= 0 && item.receivedBytes != item.totalBytes) {
        [self failLocked:item message:@"The download ended before the whole file arrived." discardPartial:NO];
    } else {
        [self finishLocked:item];
    }
}

#if GUST_TEST_HOOKS
// TEST ONLY. Without this delegate method every challenge gets the system's default handling,
// which is what release builds do.
- (void)URLSession:(NSURLSession *)session
    didReceiveChallenge:(NSURLAuthenticationChallenge *)challenge
      completionHandler:(void (^)(NSURLSessionAuthChallengeDisposition, NSURLCredential *))completionHandler {
    NSData *fixtureRoot = self.fixtureRootCertificate;
    NSURLProtectionSpace *space = challenge.protectionSpace;
    if (fixtureRoot == nil || ![space.authenticationMethod isEqualToString:NSURLAuthenticationMethodServerTrust]) {
        completionHandler(NSURLSessionAuthChallengePerformDefaultHandling, nil);
        return;
    }
    // Test fixtures only, and only for loopback hosts: trust one extra anchor but keep the
    // normal TLS policy, including hostname checks. The system trust store is untouched.
    NSString *host = space.host.lowercaseString;
    BOOL loopback = [host isEqualToString:@"localhost"] || [host isEqualToString:@"127.0.0.1"] ||
                    [host isEqualToString:@"::1"] || [host isEqualToString:@"[::1]"];
    SecTrustRef trust = space.serverTrust;
    if (trust != NULL && loopback) {
        SecCertificateRef anchor = SecCertificateCreateWithData(NULL, (__bridge CFDataRef)fixtureRoot);
        if (anchor != NULL) {
            NSArray *anchors = @[(__bridge id)anchor];
            BOOL valid = SecTrustSetAnchorCertificates(trust, (__bridge CFArrayRef)anchors) == errSecSuccess &&
                         SecTrustSetAnchorCertificatesOnly(trust, true) == errSecSuccess &&
                         SecTrustSetNetworkFetchAllowed(trust, false) == errSecSuccess &&
                         SecTrustEvaluateWithError(trust, NULL);
            CFRelease(anchor);
            if (valid) {
                completionHandler(NSURLSessionAuthChallengeUseCredential, [NSURLCredential credentialForTrust:trust]);
                return;
            }
        }
    }
    completionHandler(NSURLSessionAuthChallengeCancelAuthenticationChallenge, nil);
}
#endif

// ---- Segmented downloads ---------------------------------------------------
//
// A download that qualifies is split into byte ranges, each fetched over its own connection and
// written straight to its offset in the (sparse, pre-sized) .download file, so nothing but the
// current network chunk is ever in memory. The first connection is the original request: it
// becomes the first segment and is shortened to its share. When a connection runs out of work it
// steals the far half of the largest remaining piece. A piece that fails is retried with backoff.
// Any sign the server is not serving one consistent file (Range ignored, another ETag, a wrong
// Content-Range or length) abandons the pieces and restarts the file on a single stream.

typedef NS_ENUM(NSInteger, SegmentVerdict) {
    SegmentVerdictAccept,
    SegmentVerdictRetry,     // transient: back off and ask again
    SegmentVerdictFallback,  // the server is not behaving: go back to one stream
    SegmentVerdictFail,      // security failure: stop the download
};

static int64_t AlignDown(int64_t value) {
    return value - (value % kSegmentAlignment);
}

// Seconds from a Retry-After header in delta-seconds form (dates are ignored).
static double ParseRetryAfter(NSString *header) {
    if (header.length == 0 || header.length > 10) {
        return 0;
    }
    double seconds = header.doubleValue;
    return seconds > 0 && seconds < 1e6 ? seconds : 0;
}

- (GustSegment *)segmentForTask:(NSURLSessionTask *)task item:(GustDownloadItem *)item {
    if (item == nil || task == nil) {
        return nil;
    }
    for (GustSegment *segment in item.segments) {
        if (segment.task == task) {
            return segment;
        }
    }
    return nil;
}

// How many connections `remaining` bytes deserve: one per two minimum pieces, within the limits.
// Never more than the host allows at once: more pieces than connections would run in waves and
// leave connections idle at the end of each one.
- (NSUInteger)connectionTargetForRemaining:(int64_t)remaining minimum:(NSUInteger)minimum {
    uint64_t pieces = remaining > 0 ? (uint64_t)remaining / (2 * _minSegmentBytes) : 0;
    NSUInteger count = (NSUInteger)MIN(pieces, (uint64_t)_maxSegmentConnections);
    count = MIN(count, _maxConnectionsPerHost);
    return MIN(MAX(count, minimum), _maxSegmentConnections);
}

// Called with the headers of the first (single stream) response, after it was accepted. Turns the
// stream into the first segment and starts the others when the server and the size allow it.
- (void)considerSegmentingLocked:(GustDownloadItem *)item response:(NSHTTPURLResponse *)response {
    if (![response isKindOfClass:NSHTTPURLResponse.class] || _maxSegmentConnections < 2 || item.segmentationDisabled ||
        item.segments != nil || item.task == nil || item.fd < 0 || item.state != GustDownloadStateDownloading) {
        return;
    }
    int64_t total = item.totalBytes;
    int64_t offset = item.resumeOffset;
    int64_t remaining = total - offset;
    if (total < 0 || (uint64_t)total < _segmentThreshold || remaining < (int64_t)(2 * _minSegmentBytes)) {
        return;
    }
    // Only a strong ETag proves that two requests see the same bytes.
    if (!item.validatorIsStrongETag || item.validator.length == 0) {
        return;
    }
    NSString *acceptRanges = HeaderValue(response, @"Accept-Ranges");
    BOOL acceptsRanges = response.statusCode == 206 ||
                         (acceptRanges != nil && [acceptRanges caseInsensitiveCompare:@"bytes"] == NSOrderedSame);
    NSString *encoding = HeaderValue(response, @"Content-Encoding");
    if (!acceptsRanges || (encoding != nil && [encoding caseInsensitiveCompare:@"identity"] != NSOrderedSame)) {
        return;
    }
    // Reserve the whole file now (sparse on APFS): a full disk fails here, not at 99%.
    if (ftruncate(item.fd, (off_t)total) != 0) {
        return;
    }
    NSUInteger count = [self connectionTargetForRemaining:remaining minimum:2];
    NSMutableArray<GustSegment *> *segments = [NSMutableArray array];
    if (offset > 0) {
        GustSegment *head = [GustSegment new];  // what an earlier single stream already saved
        head.start = 0;
        head.pos = head.end = offset;
        [segments addObject:head];
    }
    int64_t boundary = offset;
    for (NSUInteger index = 0; index < count; index++) {
        int64_t next = index + 1 == count ? total : AlignDown(offset + remaining * (int64_t)(index + 1) / (int64_t)count);
        if (next <= boundary) {
            next = MIN(boundary + kSegmentAlignment, total);
        }
        GustSegment *segment = [GustSegment new];
        segment.start = segment.pos = boundary;
        segment.end = next;
        [segments addObject:segment];
        boundary = next;
    }
    GustSegment *first = segments[offset > 0 ? 1 : 0];
    first.task = item.task;
    first.ranged = response.statusCode == 206;
    first.requestedEnd = total;  // the original request runs to the end of the file
    first.attemptStart = offset;
    first.responseChecked = YES;
    item.task = nil;  // the task stays registered; it now belongs to `first`
    item.segments = segments;
    item.connectionTarget = count;
    item.effectiveURL = response.URL;
    item.resumable = YES;
    [self fillConnectionsLocked:item];
}

- (BOOL)hostAllowsAnotherConnectionLocked:(GustDownloadItem *)item active:(NSUInteger)active {
    if (active == 0) {
        return YES;  // a download's first connection is never held back
    }
    NSURL *url = item.effectiveURL ?: [NSURL URLWithString:item.URLString];
    return _hostLoad[HostKey(url)].unsignedIntegerValue < _maxConnectionsPerHost;
}

// Keeps the item's connections busy: pending pieces first, then pieces stolen from the biggest one.
- (void)fillConnectionsLocked:(GustDownloadItem *)item {
    if (_invalidated || item.state != GustDownloadStateDownloading || item.segments == nil || item.fd < 0) {
        return;
    }
    double now = MonotonicNow();
    for (;;) {
        NSUInteger active = 0;
        for (GustSegment *segment in item.segments) {
            active += segment.task != nil && !segment.done;
        }
        if (active >= item.connectionTarget || ![self hostAllowsAnotherConnectionLocked:item active:active]) {
            return;
        }
        GustSegment *next = nil;
        for (GustSegment *segment in item.segments) {
            if (segment.task == nil && !segment.done && segment.retryAt <= now) {
                next = segment;
                break;
            }
        }
        if (next == nil) {
            next = [self stealSegmentLocked:item];
        }
        if (next == nil) {
            return;
        }
        [self launchSegmentLocked:item segment:next];
    }
}

- (void)fillAllLocked {
    for (GustDownloadItem *item in [_items copy]) {
        if (item.segments != nil) {
            [self fillConnectionsLocked:item];
        }
    }
}

// Splits the largest unfinished piece in two and returns the far half as a new piece. The piece it
// came from keeps its connection and is cut short; it stops (and is cancelled) when it gets there.
- (GustSegment *)stealSegmentLocked:(GustDownloadItem *)item {
    if (item.segments.count >= kMaxSegments) {
        return nil;
    }
    GustSegment *victim = nil;
    for (GustSegment *segment in item.segments) {
        if (!segment.done && segment.remaining >= (int64_t)(2 * _minSegmentBytes) &&
            (victim == nil || segment.remaining > victim.remaining)) {
            victim = segment;
        }
    }
    if (victim == nil) {
        return nil;
    }
    int64_t middle = victim.pos + AlignDown(victim.remaining / 2);
    if (middle - victim.pos < (int64_t)_minSegmentBytes || victim.end - middle < (int64_t)_minSegmentBytes) {
        return nil;
    }
    GustSegment *thief = [GustSegment new];
    thief.start = thief.pos = middle;
    thief.end = victim.end;
    victim.end = middle;
    [item.segments insertObject:thief atIndex:[item.segments indexOfObject:victim] + 1];
    return thief;
}

- (void)launchSegmentLocked:(GustDownloadItem *)item segment:(GustSegment *)segment {
    NSURL *url = item.effectiveURL ?: [NSURL URLWithString:item.URLString];
    NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url
                                                          cachePolicy:NSURLRequestReloadIgnoringLocalCacheData
                                                      timeoutInterval:30];
    [request setValue:@"identity" forHTTPHeaderField:@"Accept-Encoding"];
    [request setValue:[NSString stringWithFormat:@"bytes=%lld-%lld", (long long)segment.pos, (long long)segment.end - 1]
        forHTTPHeaderField:@"Range"];
    [request setValue:item.validator forHTTPHeaderField:@"If-Range"];
    segment.ranged = YES;
    segment.requestedEnd = segment.end;
    segment.attemptStart = segment.pos;
    segment.responseChecked = NO;
    segment.redirects = 0;
    segment.retryAt = 0;
    NSURLSessionDataTask *task = [_session dataTaskWithRequest:request];
    segment.task = task;
    [self registerTaskLocked:task item:item];
    [task resume];
}

- (SegmentVerdict)judgeSegmentResponseLocked:(GustDownloadItem *)item
                                     segment:(GustSegment *)segment
                                    response:(NSURLResponse *)raw
                                     message:(NSString **)message
                                  retryAfter:(double *)retryAfter {
    NSHTTPURLResponse *response = [raw isKindOfClass:NSHTTPURLResponse.class] ? (NSHTTPURLResponse *)raw : nil;
    if (item.pendingFailure != nil) {
        *message = item.pendingFailure;
        return SegmentVerdictFail;
    }
    if (response == nil || response.URL == nil || [response.URL.scheme caseInsensitiveCompare:@"https"] != NSOrderedSame) {
        *message = @"The server did not answer with an HTTPS response.";
        return SegmentVerdictFail;
    }
    NSInteger status = response.statusCode;
    if (status == 206 && segment.ranged) {
        int64_t first, last, total;
        if (!ParseContentRange(HeaderValue(response, @"Content-Range"), &first, &last, &total) ||
            first != segment.attemptStart || last != segment.requestedEnd - 1 || total != item.totalBytes) {
            *message = @"The server answered a range request with the wrong range.";
            return SegmentVerdictFallback;
        }
        NSString *etag = HeaderValue(response, @"ETag");
        if (etag == nil || ![etag isEqualToString:item.validator]) {
            *message = @"The file changed while it was downloading.";
            return SegmentVerdictFallback;
        }
        NSString *encoding = HeaderValue(response, @"Content-Encoding");
        if (encoding != nil && [encoding caseInsensitiveCompare:@"identity"] != NSOrderedSame) {
            *message = @"The server compressed a range of the file.";
            return SegmentVerdictFallback;
        }
        int64_t length = response.expectedContentLength;
        if (length >= 0 && length != segment.requestedEnd - segment.attemptStart) {
            *message = @"The server sent a range of the wrong length.";
            return SegmentVerdictFallback;
        }
        return SegmentVerdictAccept;
    }
    if (status == 429 || (status >= 500 && status <= 599)) {
        *retryAfter = ParseRetryAfter(HeaderValue(response, @"Retry-After"));
        *message = [NSString stringWithFormat:@"The server answered HTTP %ld.", (long)status];
        return SegmentVerdictRetry;
    }
    *message = status == 200 ? @"The server ignored a range request."
                             : [NSString stringWithFormat:@"The server answered HTTP %ld to a range request.", (long)status];
    return SegmentVerdictFallback;
}

- (void)segmentResponseLocked:(GustDownloadItem *)item
                      segment:(GustSegment *)segment
                     response:(NSURLResponse *)response
            completionHandler:(void (^)(NSURLSessionResponseDisposition))completionHandler {
    if (item.state != GustDownloadStateDownloading) {
        completionHandler(NSURLSessionResponseCancel);
        return;
    }
    NSString *message = nil;
    double retryAfter = 0;
    SegmentVerdict verdict = [self judgeSegmentResponseLocked:item
                                                      segment:segment
                                                     response:response
                                                      message:&message
                                                   retryAfter:&retryAfter];
    if (verdict == SegmentVerdictAccept) {
        segment.responseChecked = YES;
        completionHandler(NSURLSessionResponseAllow);
        return;
    }
    // Cancelling the response ends the task; forget it now so its completion callback is ignored.
    completionHandler(NSURLSessionResponseCancel);
    [self forgetTaskLocked:segment.task];
    segment.task = nil;
    segment.responseChecked = NO;
    switch (verdict) {
        case SegmentVerdictRetry:
            // A server that pushes back on parallel requests gets fewer of them.
            if (item.connectionTarget > 1) {
                item.connectionTarget--;
            }
            [self scheduleRetryLocked:item segment:segment reason:message minimumDelay:retryAfter];
            [self fillConnectionsLocked:item];
            break;
        case SegmentVerdictFallback:
            [self fallbackToSingleStreamLocked:item];
            break;
        case SegmentVerdictFail:
        case SegmentVerdictAccept:
            [self failLocked:item message:message discardPartial:YES];
            break;
    }
}

- (void)segmentDataLocked:(GustDownloadItem *)item segment:(GustSegment *)segment data:(NSData *)data {
    if (item.fd < 0 || item.state != GustDownloadStateDownloading || !segment.responseChecked) {
        return;
    }
    int fd = item.fd;
    size_t room = (size_t)MAX(segment.remaining, (int64_t)0);
    __block size_t consumed = 0;
    __block int savedErrno = 0;
    [data enumerateByteRangesUsingBlock:^(const void *bytes, NSRange range, BOOL *stop) {
        size_t take = MIN(range.length, room - consumed);
        if (take == 0) {
            *stop = YES;
            return;
        }
        size_t wrote = PWriteFully(fd, bytes, take, segment.pos + (int64_t)consumed, &savedErrno);
        consumed += wrote;
        if (wrote < take || consumed >= room) {
            *stop = YES;
        }
    }];
    segment.pos += (int64_t)consumed;
    item.receivedBytes += (int64_t)consumed;
    if (savedErrno != 0) {
        // Keep what was written: a freed disk lets the user resume every piece where it stopped.
        [self failLocked:item
                 message:[NSString stringWithFormat:@"Could not write to disk: %s", strerror(savedErrno)]
          discardPartial:NO];
        return;
    }
    double now = MonotonicNow();
    gust_speed_record(&item->_meter, now, (uint64_t)item.receivedBytes);
    if (now - item.lastEmit >= kProgressInterval) {
        [self emitLocked:item kind:GustDownloadEventProgress];
    }
    if (segment.done) {
        if (consumed < data.length || segment.requestedEnd > segment.end) {
            // The stream carries bytes another connection owns now (a stolen share): stop it.
            [self forgetTaskLocked:segment.task];
            [segment.task cancel];
            segment.task = nil;
        }
        [self segmentFinishedLocked:item];
    }
}

- (void)segmentCompletedTaskLocked:(GustDownloadItem *)item
                           segment:(GustSegment *)segment
                              task:(NSURLSessionTask *)task
                             error:(NSError *)error {
    [self forgetTaskLocked:task];
    segment.task = nil;
    segment.responseChecked = NO;
    if (item.state != GustDownloadStateDownloading) {
        return;
    }
    if (item.pendingFailure != nil) {
        [self failLocked:item message:item.pendingFailure discardPartial:YES];
        return;
    }
    if (segment.done) {
        [self segmentFinishedLocked:item];
        return;
    }
    NSString *reason = error != nil ? error.localizedDescription : @"The server ended a range before sending all of it.";
    [self scheduleRetryLocked:item segment:segment reason:reason minimumDelay:0];
    [self fillConnectionsLocked:item];
}

// Asks for the unfinished part of `segment` again after a growing pause. A piece that moved
// forward since its last attempt starts counting failures from one again, so a flaky server that
// keeps delivering is never given up on; one that delivers nothing is, after kMaxSegmentFailures.
- (void)scheduleRetryLocked:(GustDownloadItem *)item
                    segment:(GustSegment *)segment
                     reason:(NSString *)reason
               minimumDelay:(double)minimumDelay {
    segment.failures = segment.pos > segment.attemptStart ? 1 : segment.failures + 1;
    if (segment.failures > kMaxSegmentFailures) {
        [self failLocked:item message:reason.length ? reason : @"The connection failed." discardPartial:NO];
        return;
    }
    double delay = MIN(kSegmentBackoffBase * pow(2.0, (double)segment.failures - 1), kSegmentBackoffCap);
    delay *= 0.75 + 0.5 * ((double)arc4random() / (double)UINT32_MAX);
    delay = MAX(delay, MIN(minimumDelay, kRetryAfterCap)) * _retryDelayScale;
    segment.retryAt = MonotonicNow() + delay;
    NSUInteger epoch = item.epoch;
    __weak GustDownloadManager *weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(delay * NSEC_PER_SEC)), _queue, ^{
        GustDownloadManager *strongSelf = weakSelf;
        if (strongSelf != nil && item.epoch == epoch && item.state == GustDownloadStateDownloading) {
            [strongSelf fillConnectionsLocked:item];
        }
    });
}

// Merges neighbouring finished pieces that have no connection, so the list stays short.
- (void)compactSegmentsLocked:(GustDownloadItem *)item {
    NSMutableArray<GustSegment *> *segments = item.segments;
    NSUInteger index = 0;
    while (index + 1 < segments.count) {
        GustSegment *a = segments[index], *b = segments[index + 1];
        if (a.done && b.done && a.task == nil && b.task == nil) {
            a.end = b.end;
            a.pos = b.end;
            [segments removeObjectAtIndex:index + 1];
        } else {
            index++;
        }
    }
}

// A piece reached its end: merge, finish the file if that was the last one, else give the freed
// connection more work.
- (void)segmentFinishedLocked:(GustDownloadItem *)item {
    [self compactSegmentsLocked:item];
    [self checkSegmentedCompletionLocked:item];
    [self fillConnectionsLocked:item];
    [self fillAllLocked];
}

- (void)checkSegmentedCompletionLocked:(GustDownloadItem *)item {
    if (item.state != GustDownloadStateDownloading || item.segments == nil) {
        return;
    }
    for (GustSegment *segment in item.segments) {
        if (!segment.done) {
            return;
        }
    }
    // Every piece says it is whole. Check that they tile the file exactly and that the file has
    // the announced length before it gets its real name.
    int64_t cursor = 0;
    BOOL tiled = YES;
    for (GustSegment *segment in item.segments) {
        tiled = tiled && segment.start == cursor && segment.end >= segment.start;
        cursor = segment.end;
    }
    struct stat info;
    BOOL sized = item.fd >= 0 && fstat(item.fd, &info) == 0 && (int64_t)info.st_size == item.totalBytes;
    if (!tiled || cursor != item.totalBytes || !sized) {
        [self failLocked:item message:@"The downloaded pieces do not add up to the whole file." discardPartial:YES];
        return;
    }
    [self stopTaskLocked:item];  // any piece still winding down
    item.receivedBytes = item.totalBytes;
    item.segments = nil;
    [self finishLocked:item];
}

// The server did not behave like one consistent file: drop every piece and download the file
// again on one stream, which is how it was fetched before segmenting existed.
- (void)fallbackToSingleStreamLocked:(GustDownloadItem *)item {
    [self stopTaskLocked:item];
    [self discardPartialLocked:item];  // closes and deletes the partial, forgets the pieces
    item.segmentationDisabled = YES;
    [self launchLocked:item];
}

// Continues the pieces saved in the list (after a pause, a failure or a relaunch). Returns NO,
// after discarding what was saved, when the partial file no longer matches it.
- (BOOL)launchSegmentedResumeLocked:(GustDownloadItem *)item {
    struct stat info;
    NSString *partial = item.partialPath;
    int fd = -1;
    if (partial != nil && lstat(partial.fileSystemRepresentation, &info) == 0 && S_ISREG(info.st_mode) &&
        (int64_t)info.st_size == item.totalBytes) {
        fd = open(partial.fileSystemRepresentation, O_WRONLY | O_NOFOLLOW | O_CLOEXEC);
    }
    if (fd < 0) {
        [self discardPartialLocked:item];
        return NO;
    }
    int64_t received = 0, remaining = 0;
    for (GustSegment *segment in item.segments) {
        received += segment.pos - segment.start;
        remaining += segment.remaining;
    }
    // The file already has its full length, but its holes still need disk blocks.
    NSNumber *available = nil;
    [[NSURL fileURLWithPath:item.directory] getResourceValue:&available
                                                      forKey:NSURLVolumeAvailableCapacityForImportantUsageKey
                                                       error:NULL];
    if (available != nil && remaining > available.longLongValue) {
        close(fd);
        item.state = GustDownloadStateDownloading;  // failLocked expects a running download
        [self failLocked:item message:@"There is not enough free disk space for this file." discardPartial:NO];
        return YES;  // handled: the pieces are kept so a later resume can continue
    }
    for (GustSegment *segment in item.segments) {
        segment.task = nil;
        segment.responseChecked = NO;
        segment.failures = 0;
        segment.retryAt = 0;
    }
    item.fd = fd;
    item.receivedBytes = received;
    item.resumeOffset = 0;
    item.pendingFailure = nil;
    item.redirects = 0;
    item.error = nil;
    item.effectiveURL = nil;
    item.state = GustDownloadStateDownloading;
    item.connectionTarget = [self connectionTargetForRemaining:remaining minimum:1];
    gust_speed_reset(&item->_meter);
    gust_speed_record(&item->_meter, MonotonicNow(), (uint64_t)received);
    [self emitLocked:item kind:GustDownloadEventStateChanged];
    [self saveLocked];
    if (remaining == 0) {
        [self checkSegmentedCompletionLocked:item];
    } else {
        [self fillConnectionsLocked:item];
    }
    return YES;
}

// ---- Controls --------------------------------------------------------------

// Runs `block` with the item on the manager queue; NO when there is no such download.
- (BOOL)withItem:(NSString *)identifier do:(BOOL (^)(GustDownloadItem *item))block {
    __block BOOL result = NO;
    [self sync:^{
        GustDownloadItem *item = [self itemLocked:identifier];
        result = item != nil && !self->_invalidated && block(item);
    }];
    return result;
}

- (BOOL)pauseDownload:(NSString *)identifier {
    return [self withItem:identifier do:^BOOL(GustDownloadItem *item) {
        if (item.state != GustDownloadStateDownloading && item.state != GustDownloadStateQueued) {
            return NO;
        }
        // Closing the file here, on the queue that writes it, means no byte can land after
        // the pause and the file size equals receivedBytes.
        [self stopTaskLocked:item];
        [self closeFileLocked:item];
        item.state = GustDownloadStatePaused;
        [self changedLocked:item];
        return YES;
    }];
}

- (BOOL)requeueLocked:(GustDownloadItem *)item {
    item.state = GustDownloadStateQueued;
    item.error = nil;
    item.restarted = NO;
    [self changedLocked:item];
    return YES;
}

- (BOOL)resumeDownload:(NSString *)identifier {
    return [self withItem:identifier do:^BOOL(GustDownloadItem *item) {
        if (item.state != GustDownloadStatePaused && item.state != GustDownloadStateFailed) {
            return NO;
        }
        return [self requeueLocked:item];
    }];
}

- (BOOL)retryDownload:(NSString *)identifier {
    return [self withItem:identifier do:^BOOL(GustDownloadItem *item) {
        if (item.state != GustDownloadStateFailed && item.state != GustDownloadStateCancelled) {
            return NO;
        }
        return [self requeueLocked:item];
    }];
}

- (BOOL)cancelDownload:(NSString *)identifier {
    return [self withItem:identifier do:^BOOL(GustDownloadItem *item) {
        if (item.state == GustDownloadStateCompleted || item.state == GustDownloadStateCancelled) {
            return NO;
        }
        [self stopTaskLocked:item];
        [self discardPartialLocked:item];  // closes the file and deletes it
        item.state = GustDownloadStateCancelled;
        item.error = nil;
        [self changedLocked:item];
        return YES;
    }];
}

- (BOOL)removeDownload:(NSString *)identifier trashFile:(BOOL)trashFile {
    return [self withItem:identifier do:^BOOL(GustDownloadItem *item) {
        [self stopTaskLocked:item];
        [self closeFileLocked:item];
        if (item.state == GustDownloadStateCompleted) {
            if (trashFile && item.filename.length) {
                [[NSFileManager defaultManager] trashItemAtURL:[NSURL fileURLWithPath:item.destinationPath]
                                              resultingItemURL:nil
                                                         error:NULL];
            }
        } else if (item.filename.length) {
            unlink(item.partialPath.fileSystemRepresentation);
        }
        [self->_items removeObject:item];
        [self emitLocked:item kind:GustDownloadEventRemoved];
        [self saveLocked];
        [self scheduleLocked];
        return YES;
    }];
}

- (void)clearFinished {
    [self sync:^{
        for (GustDownloadItem *item in [self->_items copy]) {
            if (item.state == GustDownloadStateCompleted || item.state == GustDownloadStateFailed ||
                item.state == GustDownloadStateCancelled) {
                if (item.state != GustDownloadStateCompleted && item.filename.length) {
                    unlink(item.partialPath.fileSystemRepresentation);
                }
                [self->_items removeObject:item];
                [self emitLocked:item kind:GustDownloadEventRemoved];
            }
        }
        [self saveLocked];
    }];
}

- (BOOL)revealDownloadInFinder:(NSString *)identifier {
    __block NSString *path = nil;
    __block BOOL exact = NO;
    [self sync:^{
        GustDownloadItem *item = [self itemLocked:identifier];
        if (item == nil) {
            return;
        }
        NSString *candidate = item.state == GustDownloadStateCompleted ? item.destinationPath : item.partialPath;
        struct stat info;
        if (candidate != nil && lstat(candidate.fileSystemRepresentation, &info) == 0) {
            path = candidate;
            exact = YES;
        } else {
            path = item.directory;  // the file is gone: show where it was
        }
    }];
    if (path == nil) {
        return NO;
    }
    NSURL *url = [NSURL fileURLWithPath:path isDirectory:!exact];
    void (^handler)(NSURL *) = self.revealHandler;
    if (handler) {
        dispatch_async(_callbackQueue, ^{
            handler(url);
        });
        return exact;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        if (exact) {
            [[NSWorkspace sharedWorkspace] activateFileViewerSelectingURLs:@[url]];
        } else {
            [[NSWorkspace sharedWorkspace] openURL:url];
        }
    });
    return exact;
}

// ---- Shutdown --------------------------------------------------------------

- (void)invalidate {
    [self sync:^{
        if (self->_invalidated) {
            return;
        }
        self->_invalidated = YES;
        for (GustDownloadItem *item in self->_items) {
            if (item.state == GustDownloadStateDownloading || item.state == GustDownloadStateQueued) {
                [self stopTaskLocked:item];
                [self closeFileLocked:item];
                item.state = GustDownloadStatePaused;
            }
        }
        if (self->_ticker) {
            dispatch_source_cancel(self->_ticker);
            self->_ticker = nil;
        }
        [self saveLocked];
        self->_saveScheduled = NO;
        [self->_session invalidateAndCancel];
    }];
}

// ---- Persistence -------------------------------------------------------------

static const NSUInteger kStateFileVersion = 1;
static const off_t kMaxStateFileBytes = 8 * 1024 * 1024;

static id JSONValue(id value) {
    return value ?: [NSNull null];
}

- (NSDictionary *)persistentRepresentation:(GustDownloadItem *)item {
    NSMutableDictionary *entry = [@{
        @"id": item.identifier,
        @"url": item.URLString,
        @"directory": item.directory,
        @"filename": item.filename ?: @"",
        @"state": @(item.state),
        @"received": @(item.receivedBytes),
        @"total": @(item.totalBytes),
        @"mimeType": item.mimeType ?: @"",
        @"validator": JSONValue(item.validator),
        @"dangerous": @(item.dangerous),
        @"quarantined": @(item.quarantined),
        @"resumable": @(item.resumable),
        @"error": JSONValue(item.error),
        @"requestedName": JSONValue(item.requestedName),
        @"createdAt": @(item.createdAt.timeIntervalSince1970),
        @"completedAt": item.completedAt ? @(item.completedAt.timeIntervalSince1970) : [NSNull null],
        @"segmentationDisabled": @(item.segmentationDisabled),
        @"strongETag": @(item.validatorIsStrongETag),
    } mutableCopy];
    if (item.segments != nil) {
        // [start, pos, end) of every piece: where each connection stopped, so a relaunch continues
        // each one instead of trusting the file size (which is the full length from the start).
        NSMutableArray *pieces = [NSMutableArray arrayWithCapacity:item.segments.count];
        for (GustSegment *segment in item.segments) {
            [pieces addObject:@[@(segment.start), @(segment.pos), @(segment.end)]];
        }
        entry[@"segments"] = pieces;
    }
    return entry;
}

// Writes the list now: a private temporary file in the same folder, fsync, then rename, so
// a crash leaves either the old list or the new one.
- (void)writeStateLocked {
    if (_stateFile.length == 0) {
        return;
    }
    NSMutableArray *list = [NSMutableArray arrayWithCapacity:_items.count];
    for (GustDownloadItem *item in _items) {
        // Saved piece positions are only true if the bytes before them are on disk. The fsync is
        // queued ahead of the write below on the same serial queue.
        [self flushFileLocked:item];
        [list addObject:[self persistentRepresentation:item]];
    }
    NSData *json = [NSJSONSerialization dataWithJSONObject:@{@"version": @(kStateFileVersion), @"downloads": list}
                                                   options:NSJSONWritingPrettyPrinted
                                                     error:NULL];
    if (json == nil) {
        return;
    }
    NSString *stateFile = _stateFile;
    void (^write)(void) = ^{
        NSString *folder = [stateFile stringByDeletingLastPathComponent];
        [[NSFileManager defaultManager] createDirectoryAtPath:folder
                                  withIntermediateDirectories:YES
                                                   attributes:@{NSFilePosixPermissions: @0700}
                                                        error:NULL];
        NSString *temporary = [NSString stringWithFormat:@"%@.%d.tmp", stateFile, getpid()];
        int fd = open(temporary.fileSystemRepresentation, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (fd < 0) {
            return;
        }
        int savedErrno = 0;
        BOOL ok = WriteFully(fd, json.bytes, json.length, &savedErrno) && fsync(fd) == 0;
        close(fd);
        if (!ok || rename(temporary.fileSystemRepresentation, stateFile.fileSystemRepresentation) != 0) {
            unlink(temporary.fileSystemRepresentation);
        }
    };
    if (_invalidated) {
        dispatch_sync(_ioQueue, write);  // the process may exit next: the list must be on disk
    } else {
        dispatch_async(_ioQueue, write);
    }
}

// Coalesces bursts of changes into one write about a quarter second later.
- (void)saveLocked {
    if (_stateFile.length == 0) {
        return;
    }
    if (_invalidated) {
        [self writeStateLocked];
        return;
    }
    if (_saveScheduled) {
        return;
    }
    _saveScheduled = YES;
    __weak GustDownloadManager *weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 4), _queue, ^{
        GustDownloadManager *strongSelf = weakSelf;
        if (strongSelf != nil && strongSelf->_saveScheduled) {
            strongSelf->_saveScheduled = NO;
            [strongSelf writeStateLocked];
        }
    });
}

// Names written by this manager are sanitized (<= 200 bytes) plus a " (n)" suffix.
static BOOL IsSafeStoredFilename(NSString *name) {
    if (name.length == 0 || [name lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > 240 ||
        [name hasPrefix:@"."] || [name containsString:@"/"] || [name containsString:@"\\"] ||
        [name rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound) {
        return NO;
    }
    NSString *prefix = [name substringToIndex:MIN(name.length, (NSUInteger)64)];
    return [GustDownloadSanitizeFilename(prefix) isEqualToString:prefix];
}

static NSString *StringField(NSDictionary *entry, NSString *key) {
    id value = entry[key];
    return [value isKindOfClass:NSString.class] ? value : nil;
}

static NSNumber *NumberField(NSDictionary *entry, NSString *key) {
    id value = entry[key];
    return [value isKindOfClass:NSNumber.class] ? value : nil;
}

// Checks saved pieces against everything we know. They must tile [0, total) exactly in order,
// each position must lie inside its piece, and the partial file must exist at the full length.
// Returns nil for anything else (including a forged list), never a partly valid one.
- (NSMutableArray<GustSegment *> *)validatedSegments:(NSArray *)raw item:(GustDownloadItem *)item {
    int64_t total = item.totalBytes;
    if (raw.count == 0 || raw.count > kMaxSegments || total <= 0 || (uint64_t)total > _maxFileBytes ||
        item.validator.length == 0 || !item.validatorIsStrongETag || item.filename.length == 0) {
        return nil;
    }
    NSMutableArray<GustSegment *> *segments = [NSMutableArray arrayWithCapacity:raw.count];
    int64_t cursor = 0;
    for (id piece in raw) {
        if (![piece isKindOfClass:NSArray.class] || ((NSArray *)piece).count != 3) {
            return nil;
        }
        NSArray *numbers = piece;
        for (id number in numbers) {
            if (![number isKindOfClass:NSNumber.class]) {
                return nil;
            }
        }
        int64_t start = [numbers[0] longLongValue], pos = [numbers[1] longLongValue], end = [numbers[2] longLongValue];
        if (start != cursor || end < start || pos < start || pos > end || end > total) {
            return nil;
        }
        GustSegment *segment = [GustSegment new];
        segment.start = start;
        segment.pos = pos;
        segment.end = end;
        [segments addObject:segment];
        cursor = end;
    }
    if (cursor != total) {
        return nil;
    }
    struct stat info;
    if (lstat(item.partialPath.fileSystemRepresentation, &info) != 0 || !S_ISREG(info.st_mode) ||
        (int64_t)info.st_size != total) {
        return nil;
    }
    return segments;
}

// Rebuilds the list from disk. Everything in the file is untrusted input: bad entries are
// dropped, names are re-validated, and sizes are re-read from the partial files.
- (void)loadStateLocked {
    if (_stateFile.length == 0) {
        return;
    }
    struct stat info;
    if (stat(_stateFile.fileSystemRepresentation, &info) != 0 || !S_ISREG(info.st_mode) ||
        info.st_size <= 0 || info.st_size > kMaxStateFileBytes) {
        return;
    }
    NSData *data = [NSData dataWithContentsOfFile:_stateFile options:NSDataReadingMappedIfSafe error:NULL];
    id root = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL] : nil;
    NSArray *entries = [root isKindOfClass:NSDictionary.class] ? ((NSDictionary *)root)[@"downloads"] : nil;
    if (![entries isKindOfClass:NSArray.class]) {
        return;
    }
    NSMutableSet *seen = [NSMutableSet set];
    for (id raw in entries) {
        if (_items.count >= kMaxListedDownloads) {
            break;
        }
        if (![raw isKindOfClass:NSDictionary.class]) {
            continue;
        }
        NSDictionary *entry = raw;
        NSString *identifier = StringField(entry, @"id");
        NSString *urlString = StringField(entry, @"url");
        NSString *directory = StringField(entry, @"directory");
        NSString *filename = StringField(entry, @"filename") ?: @"";
        NSNumber *stateNumber = NumberField(entry, @"state");
        if (identifier.length == 0 || identifier.length > 64 || [seen containsObject:identifier] ||
            ValidatedHTTPSURL(urlString, NULL) == nil || ![directory hasPrefix:@"/"] || stateNumber == nil ||
            stateNumber.integerValue < GustDownloadStateQueued || stateNumber.integerValue > GustDownloadStateCancelled) {
            continue;
        }
        // A stored name must already be a clean single component, or the entry is forged.
        if (filename.length && !IsSafeStoredFilename(filename)) {
            continue;
        }
        GustDownloadItem *item = [GustDownloadItem new];
        item.identifier = identifier;
        item.URLString = urlString;
        item.directory = [directory stringByStandardizingPath];
        item.filename = filename;
        item.state = (GustDownloadState)stateNumber.integerValue;
        item.mimeType = StringField(entry, @"mimeType") ?: @"";
        item.validator = StringField(entry, @"validator");
        item.requestedName = StringField(entry, @"requestedName");
        item.error = StringField(entry, @"error");
        item.dangerous = NumberField(entry, @"dangerous").boolValue;
        item.quarantined = NumberField(entry, @"quarantined").boolValue;
        item.resumable = NumberField(entry, @"resumable").boolValue;
        item.receivedBytes = MAX(NumberField(entry, @"received").longLongValue, 0);
        item.totalBytes = MAX(NumberField(entry, @"total").longLongValue, -1);
        NSNumber *created = NumberField(entry, @"createdAt");
        item.createdAt = [NSDate dateWithTimeIntervalSince1970:created ? created.doubleValue : 0];
        NSNumber *completed = NumberField(entry, @"completedAt");
        item.completedAt = completed ? [NSDate dateWithTimeIntervalSince1970:completed.doubleValue] : nil;

        if (item.state == GustDownloadStateQueued || item.state == GustDownloadStateDownloading) {
            // The app quit mid-transfer. The user decides whether to continue.
            item.state = GustDownloadStatePaused;
        }
        item.segmentationDisabled = NumberField(entry, @"segmentationDisabled").boolValue;
        item.validatorIsStrongETag = NumberField(entry, @"strongETag").boolValue;
        BOOL hadSegments = [entry[@"segments"] isKindOfClass:NSArray.class];
        if ((item.state == GustDownloadStatePaused || item.state == GustDownloadStateFailed) && hadSegments) {
            // Pieces of a segmented download. The partial file is the full length from the start,
            // so its size says nothing about progress: the saved positions do, once they check out.
            item.segments = [self validatedSegments:entry[@"segments"] item:item];
            if (item.segments != nil) {
                int64_t received = 0;
                for (GustSegment *segment in item.segments) {
                    received += segment.pos - segment.start;
                }
                item.receivedBytes = received;
                item.resumable = YES;
            } else {
                // Damaged or forged: start the download again, and do not leave the old partial
                // (full length, mostly holes) behind to be skipped over as "a name in use".
                if (item.filename.length) {
                    struct stat orphan;
                    NSString *path = item.partialPath;
                    if (lstat(path.fileSystemRepresentation, &orphan) == 0 && S_ISREG(orphan.st_mode)) {
                        unlink(path.fileSystemRepresentation);
                    }
                }
                item.filename = @"";
                item.receivedBytes = 0;
                item.totalBytes = -1;
                item.validator = nil;
                item.resumable = NO;
            }
        } else if (item.state == GustDownloadStatePaused || item.state == GustDownloadStateFailed) {
            struct stat partial;
            if (item.filename.length && lstat(item.partialPath.fileSystemRepresentation, &partial) == 0 &&
                S_ISREG(partial.st_mode)) {
                item.receivedBytes = partial.st_size;  // the file, not the saved counter, is the truth
            } else {
                item.filename = @"";
                item.receivedBytes = 0;
                item.validator = nil;
                item.resumable = NO;
            }
        }
        if (item.state == GustDownloadStateCancelled) {
            item.filename = @"";
            item.receivedBytes = 0;
        }
        if (item.receivedBytes == 0 && item.state != GustDownloadStateCompleted && item.segments == nil) {
            item.totalBytes = -1;
        }
        [seen addObject:identifier];
        [_items addObject:item];
    }
}
@end

// ===========================================================================
// C API
// ===========================================================================

static GustDownloadManager *ManagerFor(GustDownloadManagerRef ref) {
    return ref ? (__bridge GustDownloadManager *)ref : [GustDownloadManager sharedManager];
}

GustDownloadManagerRef gust_downloads_shared(void) {
    return (__bridge GustDownloadManagerRef)[GustDownloadManager sharedManager];
}

GustDownloadManagerRef gust_downloads_create(const char *directory, const char *state_file,
                                             uint32_t max_concurrent, uint64_t max_file_bytes) {
    @autoreleasepool {
        dispatch_queue_t queue = dispatch_queue_create("dev.gust.downloads.events", DISPATCH_QUEUE_SERIAL);
        GustDownloadManager *manager = [[GustDownloadManager alloc]
            initWithDirectory:directory ? StringFromC(directory) : nil
                    stateFile:state_file ? StringFromC(state_file) : nil
                maxConcurrent:max_concurrent
                 maxFileBytes:max_file_bytes
                callbackQueue:queue];
        return (GustDownloadManagerRef)CFBridgingRetain(manager);
    }
}

void gust_downloads_destroy(GustDownloadManagerRef ref) {
    if (ref == NULL) {
        return;
    }
    @autoreleasepool {
        GustDownloadManager *manager = CFBridgingRelease(ref);
        [manager invalidate];
    }
}

void gust_downloads_set_event_callback(GustDownloadManagerRef ref, GustDownloadEventCallback callback, void *context) {
    GustDownloadManager *manager = ManagerFor(ref);
    if (callback == NULL) {
        manager.eventHandler = nil;
        return;
    }
    manager.eventHandler = ^(GustDownloadItem *item, GustDownloadEventKind kind) {
        NSDictionary *event = @{@"event": EventName(kind), @"download": item.dictionaryRepresentation};
        NSData *json = [NSJSONSerialization dataWithJSONObject:event options:0 error:NULL];
        NSString *text = json ? [[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding] : nil;
        if (text) {
            callback(text.UTF8String, context);
        }
    };
}

void gust_downloads_set_segment_options(GustDownloadManagerRef ref, uint64_t threshold, uint64_t min_segment_bytes,
                                        uint32_t max_connections, uint32_t max_per_host) {
    [ManagerFor(ref) configureSegmentsWithThreshold:threshold
                                    minSegmentBytes:min_segment_bytes
                                     maxConnections:max_connections
                                         maxPerHost:max_per_host];
}

void gust_downloads_set_retry_scale(GustDownloadManagerRef ref, double scale) {
    [ManagerFor(ref) setRetryDelayScale:scale];
}

void gust_downloads_connection_stats(GustDownloadManagerRef ref, uint64_t *requests, uint64_t *reused,
                                     char *protocol, size_t protocol_capacity) {
    @autoreleasepool {
        NSDictionary *stats = [ManagerFor(ref) connectionStatistics];
        if (requests) {
            *requests = [stats[@"requests"] unsignedLongLongValue];
        }
        if (reused) {
            *reused = [stats[@"reused"] unsignedLongLongValue];
        }
        CopyOut(stats[@"protocol"] ?: @"", protocol, protocol_capacity);
    }
}

void gust_downloads_set_fixture_root(GustDownloadManagerRef ref, const uint8_t *der, size_t length) {
#if GUST_TEST_HOOKS
    ManagerFor(ref).fixtureRootCertificate = der && length ? [NSData dataWithBytes:der length:length] : nil;
#else
    (void)ref;
    (void)der;
    (void)length;
#endif
}

int gust_downloads_start(GustDownloadManagerRef ref, const char *url, const char *suggested_name,
                         char *identifier_out, size_t identifier_capacity, char *error_out,
                         size_t error_capacity) {
    @autoreleasepool {
        NSError *error = nil;
        GustDownloadItem *item = [ManagerFor(ref) startDownloadWithURL:StringFromC(url)
                                                         suggestedName:suggested_name ? StringFromC(suggested_name) : nil
                                                                 error:&error];
        if (item == nil) {
            CopyOut(error.localizedDescription ?: @"", error_out, error_capacity);
            return 0;
        }
        CopyOut(item.identifier, identifier_out, identifier_capacity);
        return 1;
    }
}

static void FillInfo(GustDownloadItem *item, GustDownloadInfo *out) {
    memset(out, 0, sizeof(*out));
    CopyOut(item.identifier, out->identifier, sizeof(out->identifier));
    out->state = (int32_t)item.state;
    out->received_bytes = item.receivedBytes;
    out->total_bytes = item.totalBytes;
    out->bytes_per_second = item.bytesPerSecond;
    out->eta_seconds = item.etaSeconds;
    out->dangerous = item.dangerous;
    out->quarantined = item.quarantined;
    out->resumable = item.resumable;
    CopyOut(item.filename, out->filename, sizeof(out->filename));
    CopyOut(item.destinationPath ?: @"", out->path, sizeof(out->path));
    CopyOut(item.error ?: @"", out->error, sizeof(out->error));
    CopyOut(item.mimeType ?: @"", out->mime_type, sizeof(out->mime_type));
    out->connections = (int32_t)item.connections;
    out->segment_count = (int32_t)item.segmentCount;
}

int gust_downloads_info(GustDownloadManagerRef ref, const char *identifier, GustDownloadInfo *out) {
    @autoreleasepool {
        GustDownloadItem *item = [ManagerFor(ref) downloadWithIdentifier:StringFromC(identifier)];
        if (item == nil || out == NULL) {
            return 0;
        }
        FillInfo(item, out);
        return 1;
    }
}

char *gust_downloads_list_json(GustDownloadManagerRef ref) {
    @autoreleasepool {
        NSMutableArray *list = [NSMutableArray array];
        for (GustDownloadItem *item in [ManagerFor(ref) downloads]) {
            [list addObject:item.dictionaryRepresentation];
        }
        NSData *json = [NSJSONSerialization dataWithJSONObject:list options:0 error:NULL];
        NSString *text = json ? [[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding] : @"[]";
        return strdup(text.UTF8String);
    }
}

void gust_downloads_free_string(char *text) {
    free(text);
}

NSString *const GustDownloadHandedOffMessage = @"This file is being downloaded.";

static volatile BOOL gNavigationClaimsEnabled = NO;

void GustDownloadsEnableNavigationClaims(void) {
    gNavigationClaimsEnabled = YES;
}

void gust_downloads_enable_navigation_claims(void) {
    GustDownloadsEnableNavigationClaims();
}

BOOL GustDownloadsClaimResponse(NSHTTPURLResponse *response, GustDownloadManager *manager) {
    if (manager == nil && !gNavigationClaimsEnabled) {
        return NO;
    }
    if (![response isKindOfClass:NSHTTPURLResponse.class] || response.URL == nil ||
        response.statusCode < 200 || response.statusCode >= 300 || response.statusCode == 204) {
        return NO;  // errors and empty responses show as normal pages
    }
    if (!GustDownloadShouldHandleResponse([response valueForHTTPHeaderField:@"Content-Type"],
                                          [response valueForHTTPHeaderField:@"Content-Disposition"])) {
        return NO;
    }
    NSError *error = nil;
    return [(manager ?: [GustDownloadManager sharedManager]) startDownloadWithURL:response.URL.absoluteString
                                                                    suggestedName:nil
                                                                            error:&error] != nil;
}

int gust_downloads_claim_response(GustDownloadManagerRef ref, const char *url, int status,
                                  const char *content_type, const char *content_disposition) {
    @autoreleasepool {
        NSURL *target = [NSURL URLWithString:StringFromC(url)];
        NSMutableDictionary *headers = [NSMutableDictionary dictionary];
        if (content_type && *content_type) {
            headers[@"Content-Type"] = StringFromC(content_type);
        }
        if (content_disposition && *content_disposition) {
            headers[@"Content-Disposition"] = StringFromC(content_disposition);
        }
        NSHTTPURLResponse *response = target ? [[NSHTTPURLResponse alloc] initWithURL:target
                                                                          statusCode:status
                                                                         HTTPVersion:@"HTTP/1.1"
                                                                        headerFields:headers] : nil;
        return response && GustDownloadsClaimResponse(response, ref ? ManagerFor(ref) : nil);
    }
}

int gust_downloads_pause(GustDownloadManagerRef ref, const char *identifier) {
    @autoreleasepool {
        return [ManagerFor(ref) pauseDownload:StringFromC(identifier)];
    }
}

int gust_downloads_resume(GustDownloadManagerRef ref, const char *identifier) {
    @autoreleasepool {
        return [ManagerFor(ref) resumeDownload:StringFromC(identifier)];
    }
}

int gust_downloads_cancel(GustDownloadManagerRef ref, const char *identifier) {
    @autoreleasepool {
        return [ManagerFor(ref) cancelDownload:StringFromC(identifier)];
    }
}

int gust_downloads_retry(GustDownloadManagerRef ref, const char *identifier) {
    @autoreleasepool {
        return [ManagerFor(ref) retryDownload:StringFromC(identifier)];
    }
}

int gust_downloads_remove(GustDownloadManagerRef ref, const char *identifier, int trash_file) {
    @autoreleasepool {
        return [ManagerFor(ref) removeDownload:StringFromC(identifier) trashFile:trash_file != 0];
    }
}

void gust_downloads_clear_finished(GustDownloadManagerRef ref) {
    @autoreleasepool {
        [ManagerFor(ref) clearFinished];
    }
}

int gust_downloads_reveal(GustDownloadManagerRef ref, const char *identifier) {
    @autoreleasepool {
        return [ManagerFor(ref) revealDownloadInFinder:StringFromC(identifier)];
    }
}

void gust_downloads_set_reveal_callback(GustDownloadManagerRef ref, GustDownloadRevealCallback callback,
                                        void *context) {
    ManagerFor(ref).revealHandler = callback == NULL ? nil : ^(NSURL *url) {
        callback(url.path.fileSystemRepresentation, context);
    };
}
