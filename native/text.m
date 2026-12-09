#import <CoreGraphics/CoreGraphics.h>
#import <CoreText/CoreText.h>
#import <Foundation/Foundation.h>
#import <ImageIO/ImageIO.h>
#include <stdbool.h>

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

typedef struct {
    CTTypesetterRef typesetter;
    CFStringRef string;
} GustText;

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
        paragraph->typesetter = CTTypesetterCreateWithAttributedString((__bridge CFAttributedStringRef)text);
        if (!paragraph->typesetter) {
            free(paragraph);
            return NULL;
        }
        paragraph->string = CFStringCreateCopy(kCFAllocatorDefault, (__bridge CFStringRef)text.string);
        if (!paragraph->string) {
            CFRelease(paragraph->typesetter);
            free(paragraph);
            return NULL;
        }
        return paragraph;
    }
}

void *gust_text_line(void *text, size_t start, size_t end, double width, GustLineMetrics *metrics) {
    if (start >= end) {
        return NULL;
    }
    GustText *paragraph = text;
    CTTypesetterRef typesetter = paragraph->typesetter;
    CFIndex count = CTTypesetterSuggestLineBreak(typesetter, (CFIndex)start, width);
    if (count <= 0) {
        // Lay out one complete grapheme even when it is wider than the available space.
        count = CFStringGetRangeOfComposedCharactersAtIndex(paragraph->string, (CFIndex)start).length;
    }
    if (count <= 0 || (size_t)count > end - start) {
        return NULL;
    }
    CTLineRef line = CTTypesetterCreateLine(typesetter, CFRangeMake((CFIndex)start, count));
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
    return (void *)line;
}

double gust_line_offset(void *line, size_t offset) {
    return CTLineGetOffsetForStringIndex(line, (CFIndex)offset, NULL);
}

void gust_canvas_line(void *canvas, void *line, double x, double baseline) {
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
}

void gust_text_drop(void *text) {
    GustText *paragraph = text;
    CFRelease(paragraph->string);
    CFRelease(paragraph->typesetter);
    free(paragraph);
}

void gust_line_drop(void *line) {
    CFRelease(line);
}

bool gust_write_png(const char *path, const uint8_t *pixels, size_t width, size_t height) {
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
