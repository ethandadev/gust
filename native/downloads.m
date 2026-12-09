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
