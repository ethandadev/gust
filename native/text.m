#import <CoreGraphics/CoreGraphics.h>
#import <CoreText/CoreText.h>
#import <Foundation/Foundation.h>
#import <ImageIO/ImageIO.h>
#include <stdbool.h>
#include <unistd.h>
#include <stdlib.h>
#include <string.h>
#include <dispatch/dispatch.h>
#include <zlib.h>
#include <os/lock.h>

typedef struct {
    const uint8_t *text;
    size_t length;
    double size;
    uint32_t color;
    uint32_t flags;
    double letter_spacing;
    // A positive atom_width makes the run one object replacement character that
    // reserves the given box on the line (inline-block, image, form control).
    double atom_width;
    double atom_ascent;
    double atom_descent;
} GustTextRun;

typedef struct {
    double width;
    double ascent;
    double descent;
} GustAtom;

static void atom_dealloc(void *refcon) {
    free(refcon);
}

static CGFloat atom_ascent(void *refcon) {
    return ((GustAtom *)refcon)->ascent;
}

static CGFloat atom_descent(void *refcon) {
    return ((GustAtom *)refcon)->descent;
}

static CGFloat atom_width(void *refcon) {
    return ((GustAtom *)refcon)->width;
}

typedef struct {
    double ascent;
    double descent;
    double leading;
    double width;
    size_t next;
} GustLineMetrics;

// Paragraphs longer than this are broken through a sliding window of the text.
// CTTypesetterSuggestLineBreak asks ICU for the previous break opportunity, and
// ICU's cache for a far-away offset costs time proportional to the distance from
// the start of the string, so one-word-per-line layout of a long paragraph was
// quadratic (150,000 spans at a 3 px viewport took 11 s).
#define GUST_WINDOW_THRESHOLD 4096
#define GUST_WINDOW_CHUNK 256
// Breaks this close to the end of a window may depend on text beyond it.
#define GUST_WINDOW_MARGIN 64

typedef struct {
    // Whole-paragraph typesetter for short text; NULL when windowed.
    CTTypesetterRef typesetter;
    CFStringRef string;
    CFAttributedStringRef attributed;
    CFIndex length;
    CTTypesetterRef window;
    CFIndex window_start;
    CFIndex window_end;
    CFIndex chunk;
} GustText;

// A laid-out line; offsets given to the line are paragraph offsets.
//
// A CTLine keeps its shaped glyph arrays, about 4 KB for an 80-character line, and a long page has
// thousands of lines that are not on screen. After layout has asked for the offsets it needs, the
// caller compacts the line: the CTLine is released and only the line's attributed text is kept.
// Drawing rebuilds the CTLine from it; a small shared ring keeps recently drawn lines so
// scrolling does not shape them again.
typedef struct {
    CTLineRef line;
    CFIndex base;
    CFAttributedStringRef piece;
    int ring_slot;
} GustLine;

#define GUST_LINE_RING 192
static GustLine *line_ring[GUST_LINE_RING];
static unsigned line_ring_next;
static os_unfair_lock line_ring_lock = OS_UNFAIR_LOCK_INIT;

static bool has_rtl(CFStringRef string, CFRange range) {
    UniChar buffer[256];
    while (range.length > 0) {
        CFIndex count = range.length < 256 ? range.length : 256;
        CFStringGetCharacters(string, CFRangeMake(range.location, count), buffer);
        for (CFIndex index = 0; index < count; ++index) {
            UniChar c = buffer[index];
            if ((c >= 0x0590 && c <= 0x08FF) || (c >= 0xFB1D && c <= 0xFEFF)
                || (c >= 0xD800 && c <= 0xDFFF)) {
                return true;
            }
        }
        range.location += count;
        range.length -= count;
    }
    return false;
}

// Returns the line's CTLine retained (release it after use), shaping it again after a compaction.
// Another thread's insertion can evict a ring entry at any time, so the pointer is read and
// retained under the lock and eviction only drops the ring's own reference.
static CTLineRef line_acquire(GustLine *line) {
    os_unfair_lock_lock(&line_ring_lock);
    CTLineRef shaped = line->line;
    if (!shaped && line->piece) {
        shaped = CTLineCreateWithAttributedString(line->piece);
        if (shaped) {
            line->line = shaped;
            unsigned slot = line_ring_next++ % GUST_LINE_RING;
            GustLine *evicted = line_ring[slot];
            if (evicted && evicted != line) {
                if (evicted->line) {
                    CFRelease(evicted->line);
                    evicted->line = NULL;
                }
                evicted->ring_slot = -1;
            }
            line_ring[slot] = line;
            line->ring_slot = (int)slot;
        }
    }
    if (shaped) {
        CFRetain(shaped);
    }
    os_unfair_lock_unlock(&line_ring_lock);
    return shaped;
}

static void rgba(uint32_t color, CGFloat out[4]) {
    out[0] = ((color >> 24) & 255) / 255.0;
    out[1] = ((color >> 16) & 255) / 255.0;
    out[2] = ((color >> 8) & 255) / 255.0;
    out[3] = (color & 255) / 255.0;
}

void *gust_canvas_new(uint8_t *pixels, size_t width, size_t height, double scale) {
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (!space) {
        return NULL;
    }
    CGContextRef context = CGBitmapContextCreate(pixels, width, height, 8, width * 4, space,
        kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little);
    CGColorSpaceRelease(space);
    if (context) {
        CGContextTranslateCTM(context, 0, height);
        CGContextScaleCTM(context, scale, -scale);
    }
    return context;
}

void gust_canvas_drop(void *canvas) {
    CGContextRelease(canvas);
}

void gust_canvas_fill(void *canvas, double x, double y, double width, double height, uint32_t color) {
    CGFloat channels[4];
    rgba(color, channels);
    CGContextSetRGBFillColor(canvas, channels[0], channels[1], channels[2], channels[3]);
    CGContextFillRect(canvas, CGRectMake(x, y, width, height));
}

void gust_canvas_image(void *canvas, double x, double y, double width, double height,
                       uint32_t pixel_width, uint32_t pixel_height, const uint8_t *pixels) {
    size_t length = (size_t)pixel_width * pixel_height * 4;
    uint8_t *premultiplied = malloc(length);
    if (!premultiplied) return;
    for (size_t i = 0; i < length; i += 4) {
        unsigned alpha = pixels[i + 3];
        premultiplied[i] = (pixels[i] * alpha + 127) / 255;
        premultiplied[i + 1] = (pixels[i + 1] * alpha + 127) / 255;
        premultiplied[i + 2] = (pixels[i + 2] * alpha + 127) / 255;
        premultiplied[i + 3] = alpha;
    }
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef bitmap = CGBitmapContextCreate(premultiplied, pixel_width, pixel_height, 8,
        pixel_width * 4, space, kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
    CGImageRef image = bitmap ? CGBitmapContextCreateImage(bitmap) : NULL;
    if (image) {
        CGContextSaveGState(canvas);
        CGContextTranslateCTM(canvas, x, y + height);
        CGContextScaleCTM(canvas, 1, -1);
        CGContextDrawImage(canvas, CGRectMake(0, 0, width, height), image);
        CGContextRestoreGState(canvas);
        CGImageRelease(image);
    }
    if (bitmap) CGContextRelease(bitmap);
    if (space) CGColorSpaceRelease(space);
    free(premultiplied);
}

void *gust_text_new(const GustTextRun *runs, size_t count) {
    @autoreleasepool {
        NSMutableAttributedString *text = [[NSMutableAttributedString alloc] init];
        for (size_t index = 0; index < count; ++index) {
            GustTextRun run = runs[index];
            NSString *string = [[NSString alloc] initWithBytes:run.text length:run.length
                                                     encoding:NSUTF8StringEncoding];
            if (!string) {
                return NULL;
            }
            BOOL bold = (run.flags & 1) != 0;
            BOOL italic = (run.flags & 2) != 0;
            unsigned family = (run.flags >> 3) & 3;
            CTFontRef font;
            if (family == 0) {
                font = CTFontCreateWithName(CFSTR("Times"), run.size, NULL);
            } else if (family == 2) {
                font = CTFontCreateWithName(CFSTR("Menlo"), run.size, NULL);
            } else {
                font = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, run.size, NULL);
            }
            if (!font) {
                return NULL;
            }
            CTFontSymbolicTraits traits = (bold ? kCTFontBoldTrait : 0)
                | (italic ? kCTFontItalicTrait : 0);
            if (traits) {
                CTFontRef styled = CTFontCreateCopyWithSymbolicTraits(font, run.size, NULL,
                                                                      traits, traits);
                if (styled) {
                    CFRelease(font);
                    font = styled;
                }
            }
            CGFloat channels[4];
            rgba(run.color, channels);
            CGColorRef color = CGColorCreateSRGB(channels[0], channels[1], channels[2], channels[3]);
            if (!color) {
                CFRelease(font);
                return NULL;
            }
            NSMutableDictionary *attributes = [@{
                (__bridge NSString *)kCTFontAttributeName: (__bridge id)font,
                (__bridge NSString *)kCTForegroundColorAttributeName: (__bridge id)color,
                (__bridge NSString *)kCTUnderlineStyleAttributeName:
                    @((run.flags & 4) ? kCTUnderlineStyleSingle : kCTUnderlineStyleNone),
            } mutableCopy];
            if (run.flags & 32) {
                attributes[@"GustStrike"] = @YES;
            }
            if (run.letter_spacing != 0) {
                attributes[(__bridge NSString *)kCTKernAttributeName] = @(run.letter_spacing);
            }
            if (run.flags & 64) {
                GustAtom *atom = malloc(sizeof(*atom));
                if (atom) {
                    atom->width = run.atom_width;
                    atom->ascent = run.atom_ascent;
                    atom->descent = run.atom_descent;
                    CTRunDelegateCallbacks callbacks = {
                        .version = kCTRunDelegateCurrentVersion,
                        .dealloc = atom_dealloc,
                        .getAscent = atom_ascent,
                        .getDescent = atom_descent,
                        .getWidth = atom_width,
                    };
                    CTRunDelegateRef delegate = CTRunDelegateCreate(&callbacks, atom);
                    if (delegate) {
                        attributes[(__bridge NSString *)kCTRunDelegateAttributeName] =
                            (__bridge id)delegate;
                        CFRelease(delegate);
                    } else {
                        free(atom);
                    }
                }
            }
            [text appendAttributedString:[[NSAttributedString alloc] initWithString:string
                                                                         attributes:attributes]];
            CGColorRelease(color);
            CFRelease(font);
        }
        GustText *paragraph = calloc(1, sizeof(*paragraph));
        if (!paragraph) {
            return NULL;
        }
        paragraph->attributed = CFAttributedStringCreateCopy(kCFAllocatorDefault,
                                                             (__bridge CFAttributedStringRef)text);
        paragraph->string = CFStringCreateCopy(kCFAllocatorDefault, (__bridge CFStringRef)text.string);
        if (!paragraph->attributed || !paragraph->string) {
            if (paragraph->attributed) CFRelease(paragraph->attributed);
            if (paragraph->string) CFRelease(paragraph->string);
            free(paragraph);
            return NULL;
        }
        paragraph->length = CFStringGetLength(paragraph->string);
        paragraph->chunk = GUST_WINDOW_CHUNK;
        if (paragraph->length <= GUST_WINDOW_THRESHOLD) {
            paragraph->typesetter = CTTypesetterCreateWithAttributedString(paragraph->attributed);
            if (!paragraph->typesetter) {
                CFRelease(paragraph->attributed);
                CFRelease(paragraph->string);
                free(paragraph);
                return NULL;
            }
        }
        return paragraph;
    }
}

// Points the window at [start, start + chunk), without splitting a grapheme.
static bool text_set_window(GustText *paragraph, CFIndex start, CFIndex chunk) {
    CFIndex end = start + chunk;
    if (end >= paragraph->length) {
        end = paragraph->length;
    } else {
        CFRange cluster = CFStringGetRangeOfComposedCharactersAtIndex(paragraph->string, end);
        end = cluster.location > start ? cluster.location : cluster.location + cluster.length;
    }
    CFAttributedStringRef piece = CFAttributedStringCreateWithSubstring(
        kCFAllocatorDefault, paragraph->attributed, CFRangeMake(start, end - start));
    if (!piece) {
        return false;
    }
    CTTypesetterRef window = CTTypesetterCreateWithAttributedString(piece);
    CFRelease(piece);
    if (!window) {
        return false;
    }
    if (paragraph->window) {
        CFRelease(paragraph->window);
    }
    paragraph->window = window;
    paragraph->window_start = start;
    paragraph->window_end = end;
    paragraph->chunk = chunk;
    return true;
}

void *gust_text_line(void *text, size_t start, size_t end, double width, GustLineMetrics *metrics) {
    if (start >= end) {
        return NULL;
    }
    GustText *paragraph = text;
    CTTypesetterRef typesetter = paragraph->typesetter;
    CFIndex base = 0;
    CFIndex count;
    if (typesetter) {
        count = CTTypesetterSuggestLineBreak(typesetter, (CFIndex)start, width);
    } else {
        CFIndex chunk = paragraph->chunk;
        for (;;) {
            if (!paragraph->window || (CFIndex)start < paragraph->window_start
                || (CFIndex)start >= paragraph->window_end) {
                chunk = paragraph->chunk;
                if (!text_set_window(paragraph, (CFIndex)start, chunk)) {
                    return NULL;
                }
            }
            count = CTTypesetterSuggestLineBreak(paragraph->window,
                (CFIndex)start - paragraph->window_start, width);
            CFIndex line_end = (CFIndex)start + (count > 0 ? count : 1);
            if (paragraph->window_end >= paragraph->length
                || line_end + GUST_WINDOW_MARGIN <= paragraph->window_end) {
                break;
            }
            // The line reaches the end of the window: look at more text from this line on.
            chunk *= 2;
            if (!text_set_window(paragraph, (CFIndex)start, chunk)) {
                return NULL;
            }
        }
        typesetter = paragraph->window;
        base = paragraph->window_start;
        // Size later windows to a few lines: SuggestLineBreak's cost grows with the window.
        CFIndex wanted = 3 * (count > 0 ? count : 1) + 2 * GUST_WINDOW_MARGIN;
        paragraph->chunk = wanted < GUST_WINDOW_CHUNK ? GUST_WINDOW_CHUNK : wanted;
    }
    if (count <= 0) {
        // Lay out one complete grapheme even when it is wider than the available space.
        count = CFStringGetRangeOfComposedCharactersAtIndex(paragraph->string, (CFIndex)start).length;
    }
    if (count <= 0 || (size_t)count > end - start) {
        return NULL;
    }
    CTLineRef line = CTTypesetterCreateLine(typesetter, CFRangeMake((CFIndex)start - base, count));
    if (!line) {
        return NULL;
    }
    CGFloat ascent = 0;
    CGFloat descent = 0;
    CGFloat leading = 0;
    metrics->width = CTLineGetTypographicBounds(line, &ascent, &descent, &leading);
    metrics->ascent = ascent;
    metrics->descent = descent;
    metrics->leading = leading;
    metrics->next = start + (size_t)count;
    GustLine *result = malloc(sizeof(*result));
    if (!result) {
        CFRelease(line);
        return NULL;
    }
    result->line = line;
    result->base = base;
    result->piece = NULL;
    result->ring_slot = -1;
    return result;
}

// Lets go of the shaped glyphs once layout has the offsets it needs; the line is rebuilt when drawn.
void gust_line_compact(void *line, void *text, size_t start, size_t end) {
    GustLine *wrapped = line;
    GustText *paragraph = text;
    if (wrapped->piece || !wrapped->line || end <= start || (CFIndex)end > paragraph->length) {
        return;
    }
    CFRange range = CFRangeMake((CFIndex)start, (CFIndex)(end - start));
    if (has_rtl(paragraph->string, range)) {
        return;
    }
    CFAttributedStringRef piece = CFAttributedStringCreateWithSubstring(
        kCFAllocatorDefault, paragraph->attributed, range);
    if (!piece) {
        return;
    }
    wrapped->piece = piece;
    CFRelease(wrapped->line);
    wrapped->line = NULL;
    wrapped->base = (CFIndex)start;
}

double gust_line_offset(void *line, size_t offset) {
    GustLine *wrapped = line;
    CFIndex relative = (CFIndex)offset - wrapped->base;
    CTLineRef shaped = line_acquire(wrapped);
    if (!shaped) {
        return 0.0;
    }
    double result = CTLineGetOffsetForStringIndex(shaped, relative < 0 ? 0 : relative, NULL);
    CFRelease(shaped);
    return result;
}

void gust_canvas_line(void *canvas, void *wrapped_line, double x, double baseline) {
    CTLineRef line = line_acquire((GustLine *)wrapped_line);
    if (!line) {
        return;
    }
    CGContextRef context = canvas;
    CGContextSaveGState(context);
    CGContextTranslateCTM(context, x, baseline);
    CGContextScaleCTM(context, 1, -1);
    CGContextSetTextMatrix(context, CGAffineTransformIdentity);
    CGContextSetTextPosition(context, 0, 0);
    CTLineDraw(line, context);
    CFArrayRef runs = CTLineGetGlyphRuns(line);
    for (CFIndex index = 0; index < CFArrayGetCount(runs); ++index) {
        CTRunRef run = CFArrayGetValueAtIndex(runs, index);
        CFDictionaryRef attributes = CTRunGetAttributes(run);
        if (!CFDictionaryContainsKey(attributes, CFSTR("GustStrike")) || CTRunGetGlyphCount(run) == 0) {
            continue;
        }
        CGPoint origin;
        CTRunGetPositions(run, CFRangeMake(0, 1), &origin);
        CGFloat ascent = 0;
        double width = CTRunGetTypographicBounds(run, CFRangeMake(0, 0), &ascent, NULL, NULL);
        CGColorRef color = (CGColorRef)CFDictionaryGetValue(attributes, kCTForegroundColorAttributeName);
        if (color) {
            CGContextSetFillColorWithColor(context, color);
        }
        CGFloat thickness = MAX(1.0, ascent / 14.0);
        CGContextFillRect(context, CGRectMake(origin.x, -ascent * 0.32 - thickness / 2, width, thickness));
    }
    CGContextRestoreGState(context);
    CFRelease(line);
}

void gust_text_drop(void *text) {
    GustText *paragraph = text;
    CFRelease(paragraph->string);
    CFRelease(paragraph->attributed);
    if (paragraph->typesetter) CFRelease(paragraph->typesetter);
    if (paragraph->window) CFRelease(paragraph->window);
    free(paragraph);
}

void gust_line_drop(void *line) {
    GustLine *wrapped = line;
    if (wrapped->ring_slot >= 0) {
        os_unfair_lock_lock(&line_ring_lock);
        if (line_ring[wrapped->ring_slot] == wrapped) {
            line_ring[wrapped->ring_slot] = NULL;
        }
        os_unfair_lock_unlock(&line_ring_lock);
    }
    if (wrapped->line) CFRelease(wrapped->line);
    if (wrapped->piece) CFRelease(wrapped->piece);
    free(wrapped);
}

static bool write_png_imageio(const char *path, const uint8_t *pixels, size_t width, size_t height) {
    @autoreleasepool {
        NSString *filePath = [NSString stringWithUTF8String:path];
        if (filePath.length == 0 || width == 0 || height == 0) {
            return false;
        }

        CGColorSpaceRef colorSpace = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (!colorSpace) {
            return false;
        }
        size_t rowBytes = width * 4;
        CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, pixels, rowBytes * height, NULL);
        if (!provider) {
            CGColorSpaceRelease(colorSpace);
            return false;
        }
        CGBitmapInfo format = (CGBitmapInfo)kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little;
        CGImageRef image = CGImageCreate(width, height, 8, 32, rowBytes, colorSpace, format,
                                         provider, NULL, false, kCGRenderingIntentDefault);
        CGDataProviderRelease(provider);
        CGColorSpaceRelease(colorSpace);
        if (!image) {
            return false;
        }

        // Stage the encoded bytes so a failed write leaves an existing screenshot intact.
        NSMutableData *encoded = [NSMutableData data];
        CGImageDestinationRef destination = CGImageDestinationCreateWithData(
            (__bridge CFMutableDataRef)encoded, CFSTR("public.png"), 1, NULL);
        bool success = false;
        if (destination) {
            CGImageDestinationAddImage(destination, image, NULL);
            success = CGImageDestinationFinalize(destination)
                && [encoded writeToFile:filePath options:NSDataWritingAtomic error:nil];
            CFRelease(destination);
        }
        CGImageRelease(image);
        return success;
    }
}

// Direct PNG encoder. ImageIO spends several milliseconds on its encoder
// start-up and default compression for what is usually a mostly flat frame, so
// the common case is encoded here with zlib at its fastest level and the Up
// filter. Large frames are split into horizontal bands that deflate in
// parallel; each band ends on a byte-aligned flush point, so the concatenated
// raw deflate data is one valid stream whose Adler-32 is combined afterwards.
// Anything unexpected falls back to ImageIO.
static void png_put32(uint8_t *out, uint32_t value) {
    out[0] = (uint8_t)(value >> 24);
    out[1] = (uint8_t)(value >> 16);
    out[2] = (uint8_t)(value >> 8);
    out[3] = (uint8_t)value;
}

static bool png_chunk(FILE *file, const char type[4], const uint8_t *data, uint32_t length) {
    uint8_t header[8];
    png_put32(header, length);
    memcpy(header + 4, type, 4);
    uLong crc = crc32(0, (const Bytef *)type, 4);
    if (length) {
        crc = crc32(crc, data, length);
    }
    uint8_t trailer[4];
    png_put32(trailer, (uint32_t)crc);
    return fwrite(header, 1, 8, file) == 8
        && (length == 0 || fwrite(data, 1, length, file) == length)
        && fwrite(trailer, 1, 4, file) == 4;
}

typedef struct {
    uint8_t *data;
    size_t used;
    uLong adler;
    size_t input;
    bool ok;
} PngBand;

// Writes one pixel row as RGB or RGBA, un-premultiplying when alpha is present.
static void png_row(const uint8_t *source, uint8_t *raw, size_t width, bool opaque) {
    if (opaque) {
        for (size_t x = 0; x < width; ++x) {
            raw[x * 3] = source[x * 4 + 2];
            raw[x * 3 + 1] = source[x * 4 + 1];
            raw[x * 3 + 2] = source[x * 4];
        }
        return;
    }
    for (size_t x = 0; x < width; ++x) {
        unsigned b = source[x * 4], g = source[x * 4 + 1], r = source[x * 4 + 2], a = source[x * 4 + 3];
        if (a != 0 && a != 255) {
            r = (r * 255u + a / 2) / a;
            g = (g * 255u + a / 2) / a;
            b = (b * 255u + a / 2) / a;
            r = r > 255 ? 255 : r;
            g = g > 255 ? 255 : g;
            b = b > 255 ? 255 : b;
        }
        raw[x * 4] = (uint8_t)r;
        raw[x * 4 + 1] = (uint8_t)g;
        raw[x * 4 + 2] = (uint8_t)b;
        raw[x * 4 + 3] = (uint8_t)a;
    }
}

static void png_encode_band(PngBand *band, const uint8_t *pixels, size_t width, size_t first,
                            size_t end, size_t height, bool opaque) {
    size_t channels = opaque ? 3 : 4;
    size_t row_bytes = width * channels;
    uint8_t *rows = malloc(row_bytes * 2 + 1);
    // Start small; most frames compress to a tiny fraction of their raw size.
    size_t reserved = 64 * 1024;
    band->data = malloc(reserved);
    band->used = 0;
    band->adler = adler32(0, Z_NULL, 0);
    band->input = 0;
    band->ok = false;
    z_stream stream;
    memset(&stream, 0, sizeof(stream));
    if (!rows || !band->data || deflateInit2(&stream, 1, Z_DEFLATED, -15, 9, Z_DEFAULT_STRATEGY) != Z_OK) {
        free(rows);
        free(band->data);
        band->data = NULL;
        return;
    }
    // rows holds one filter byte and the current raw row, followed by the previous raw row.
    uint8_t *raw = rows + 1;
    uint8_t *previous = rows + 1 + row_bytes;
    if (first > 0) {
        png_row(pixels + (first - 1) * width * 4, previous, width, opaque);
    } else {
        memset(previous, 0, row_bytes);
    }
    // Filtered output is built in place over a scratch row.
    uint8_t *filtered = malloc(row_bytes + 1);
    if (!filtered) {
        deflateEnd(&stream);
        free(rows);
        free(band->data);
        band->data = NULL;
        return;
    }
    bool ok = true;
    for (size_t y = first; y < end && ok; ++y) {
        png_row(pixels + y * width * 4, raw, width, opaque);
        filtered[0] = 2;
        for (size_t i = 0; i < row_bytes; ++i) {
            filtered[i + 1] = (uint8_t)(raw[i] - previous[i]);
        }
        memcpy(previous, raw, row_bytes);
        band->adler = adler32(band->adler, filtered, (uInt)(row_bytes + 1));
        band->input += row_bytes + 1;
        stream.next_in = filtered;
        stream.avail_in = (uInt)(row_bytes + 1);
        int flush = (y + 1 == end) ? (end == height ? Z_FINISH : Z_FULL_FLUSH) : Z_NO_FLUSH;
        int status;
        do {
            if (reserved - band->used < 16384) {
                uint8_t *bigger = realloc(band->data, reserved * 2);
                if (!bigger) {
                    ok = false;
                    break;
                }
                band->data = bigger;
                reserved *= 2;
            }
            stream.next_out = band->data + band->used;
            stream.avail_out = (uInt)(reserved - band->used);
            status = deflate(&stream, flush);
            if (status == Z_STREAM_ERROR) {
                ok = false;
                break;
            }
            band->used = reserved - stream.avail_out;
        } while (stream.avail_in > 0 || stream.avail_out == 0
                 || (flush == Z_FINISH && status != Z_STREAM_END));
    }
    deflateEnd(&stream);
    free(filtered);
    free(rows);
    band->ok = ok;
    if (!ok) {
        free(band->data);
        band->data = NULL;
    }
}

static bool write_png_direct(const char *path, const uint8_t *pixels, size_t width, size_t height) {
    if (width > 0x7fffffffu / 8 || height > 0x7fffffffu) {
        return false;
    }
    size_t count = width * height;
    bool opaque = true;
    for (size_t i = 0; i < count; ++i) {
        if (pixels[i * 4 + 3] != 255) {
            opaque = false;
            break;
        }
    }
    size_t channels = opaque ? 3 : 4;
    size_t bands = count >= 160000 ? 4 : 1;
    if (height < bands * 16) {
        bands = 1;
    }
    PngBand parts[4];
    memset(parts, 0, sizeof(parts));
    size_t step = (height + bands - 1) / bands;
    PngBand *slots = parts;
    if (bands == 1) {
        png_encode_band(&parts[0], pixels, width, 0, height, height, opaque);
    } else {
        dispatch_apply(bands, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^(size_t index) {
            size_t first = index * step;
            size_t end = first + step < height ? first + step : height;
            png_encode_band(&slots[index], pixels, width, first, end, height, opaque);
        });
    }
    bool ok = true;
    size_t total = 6;  // zlib header and Adler-32 trailer.
    uLong adler = adler32(0, Z_NULL, 0);
    for (size_t i = 0; i < bands; ++i) {
        ok = ok && parts[i].ok;
        total += parts[i].used;
        adler = i == 0 ? parts[i].adler : adler32_combine(adler, parts[i].adler, (z_off_t)parts[i].input);
    }
    if (!ok || total > 0x7fffffffu) {
        for (size_t i = 0; i < bands; ++i) {
            free(parts[i].data);
        }
        return false;
    }
    uint8_t *packed = malloc(total);
    if (!packed) {
        for (size_t i = 0; i < bands; ++i) {
            free(parts[i].data);
        }
        return false;
    }
    size_t used = 0;
    packed[used++] = 0x78;  // 32 KiB window, fastest-compression hint.
    packed[used++] = 0x01;
    for (size_t i = 0; i < bands; ++i) {
        memcpy(packed + used, parts[i].data, parts[i].used);
        used += parts[i].used;
        free(parts[i].data);
    }
    png_put32(packed + used, (uint32_t)adler);
    used += 4;

    // Stage the file so a failed write leaves an existing screenshot intact.
    size_t path_length = strlen(path);
    char *staging = malloc(path_length + 32);
    if (!staging) {
        free(packed);
        return false;
    }
    snprintf(staging, path_length + 32, "%s.gust-tmp-%d", path, (int)getpid());
    FILE *file = fopen(staging, "wb");
    bool written = false;
    if (file) {
        static const uint8_t signature[8] = {137, 80, 78, 71, 13, 10, 26, 10};
        uint8_t header[13];
        png_put32(header, (uint32_t)width);
        png_put32(header + 4, (uint32_t)height);
        header[8] = 8;
        header[9] = opaque ? 2 : 6;
        header[10] = header[11] = header[12] = 0;
        uint8_t srgb = 0;
        written = fwrite(signature, 1, 8, file) == 8
            && png_chunk(file, "IHDR", header, 13)
            && png_chunk(file, "sRGB", &srgb, 1)
            && png_chunk(file, "IDAT", packed, (uint32_t)used)
            && png_chunk(file, "IEND", NULL, 0);
        written = (fclose(file) == 0) && written;
        if (written) {
            written = rename(staging, path) == 0;
        }
        if (!written) {
            unlink(staging);
        }
    }
    (void)channels;
    free(staging);
    free(packed);
    return written;
}

bool gust_write_png(const char *path, const uint8_t *pixels, size_t width, size_t height) {
    if (!path || !path[0] || width == 0 || height == 0) {
        return false;
    }
    if (write_png_direct(path, pixels, width, height)) {
        return true;
    }
    return write_png_imageio(path, pixels, width, height);
}
