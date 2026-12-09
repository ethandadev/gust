#import <CoreGraphics/CoreGraphics.h>
#import <CoreText/CoreText.h>
#import <Foundation/Foundation.h>
#import <ImageIO/ImageIO.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

// Box decoration painting: backgrounds, gradients, borders, radii, shadows,
// clips, group opacity and decoded images for the layout engine.

typedef struct {
    double x, y, w, h;
    double radii[4];      // top-left, top-right, bottom-right, bottom-left
    uint32_t background;  // RGBA, alpha 0 means none
    uint32_t reserved;
    double widths[4];     // top, right, bottom, left
    uint32_t colors[4];
    uint32_t styles[4];   // 0 none, 1 solid, 2 dashed, 3 dotted, 4 double, 5 inset
} GustBox;

typedef struct {
    double dx, dy, blur, spread;
    uint32_t color;
    uint32_t inset;
} GustShadow;

typedef struct {
    double angle;
    int32_t corner_x, corner_y;
    uint32_t count;
    float positions[6];
    uint32_t colors[6];
} GustGradient;

static void channels(uint32_t color, CGFloat out[4]) {
    out[0] = ((color >> 24) & 255) / 255.0;
    out[1] = ((color >> 16) & 255) / 255.0;
    out[2] = ((color >> 8) & 255) / 255.0;
    out[3] = (color & 255) / 255.0;
}

static void set_fill(CGContextRef c, uint32_t color) {
    CGFloat ch[4];
    channels(color, ch);
    CGContextSetRGBFillColor(c, ch[0], ch[1], ch[2], ch[3]);
}

static void set_stroke(CGContextRef c, uint32_t color) {
    CGFloat ch[4];
    channels(color, ch);
    CGContextSetRGBStrokeColor(c, ch[0], ch[1], ch[2], ch[3]);
}

static double clampd(double v, double lo, double hi) {
    return v < lo ? lo : (v > hi ? hi : v);
}

static void add_rrect(CGContextRef c, CGRect r, const double radii[4]) {
    double maxr = fmin(r.size.width, r.size.height) / 2.0;
    double tl = clampd(radii[0], 0, maxr), tr = clampd(radii[1], 0, maxr);
    double br = clampd(radii[2], 0, maxr), bl = clampd(radii[3], 0, maxr);
    CGFloat minx = CGRectGetMinX(r), miny = CGRectGetMinY(r);
    CGFloat maxx = CGRectGetMaxX(r), maxy = CGRectGetMaxY(r);
    if (tl <= 0 && tr <= 0 && br <= 0 && bl <= 0) {
        CGContextAddRect(c, r);
        return;
    }
    CGContextMoveToPoint(c, minx + tl, miny);
    CGContextAddLineToPoint(c, maxx - tr, miny);
    if (tr > 0) CGContextAddArcToPoint(c, maxx, miny, maxx, miny + tr, tr);
    CGContextAddLineToPoint(c, maxx, maxy - br);
    if (br > 0) CGContextAddArcToPoint(c, maxx, maxy, maxx - br, maxy, br);
    CGContextAddLineToPoint(c, minx + bl, maxy);
    if (bl > 0) CGContextAddArcToPoint(c, minx, maxy, minx, maxy - bl, bl);
    CGContextAddLineToPoint(c, minx, miny + tl);
    if (tl > 0) CGContextAddArcToPoint(c, minx, miny, minx + tl, miny, tl);
    CGContextClosePath(c);
}

static void fill_polygon(CGContextRef c, CGPoint a, CGPoint b, CGPoint d, CGPoint e) {
    CGContextBeginPath(c);
    CGContextMoveToPoint(c, a.x, a.y);
    CGContextAddLineToPoint(c, b.x, b.y);
    CGContextAddLineToPoint(c, d.x, d.y);
    CGContextAddLineToPoint(c, e.x, e.y);
    CGContextClosePath(c);
    CGContextFillPath(c);
}

// Draws the ring between `outer` and the box inset by `widths`.
static void draw_ring(CGContextRef c, CGRect outer, const double radii[4], const double widths[4],
                      const uint32_t colors[4], const uint32_t styles[4]) {
    double wt = widths[0], wr = widths[1], wb = widths[2], wl = widths[3];
    if (wt <= 0 && wr <= 0 && wb <= 0 && wl <= 0) return;
    CGRect inner = CGRectMake(outer.origin.x + wl, outer.origin.y + wt,
                              fmax(0, outer.size.width - wl - wr),
                              fmax(0, outer.size.height - wt - wb));
    double inner_radii[4];
    for (int i = 0; i < 4; ++i) {
        double side = (i == 0 || i == 3) ? 0 : 0;
        (void)side;
    }
    inner_radii[0] = fmax(0, radii[0] - (wl + wt) / 2);
    inner_radii[1] = fmax(0, radii[1] - (wr + wt) / 2);
    inner_radii[2] = fmax(0, radii[2] - (wr + wb) / 2);
    inner_radii[3] = fmax(0, radii[3] - (wl + wb) / 2);
    CGContextSaveGState(c);
    CGContextBeginPath(c);
    add_rrect(c, outer, radii);
    add_rrect(c, inner, inner_radii);
    CGContextEOClip(c);
    CGFloat x = outer.origin.x, y = outer.origin.y, w = outer.size.width, h = outer.size.height;
    bool same = colors[0] == colors[1] && colors[1] == colors[2] && colors[2] == colors[3];
    bool all_solid = true;
    for (int i = 0; i < 4; ++i) {
        if (widths[i] > 0 && styles[i] != 1 && styles[i] != 5) all_solid = false;
    }
    if (same && all_solid && wt == wr && wr == wb && wb == wl) {
        set_fill(c, colors[0]);
        CGContextFillRect(c, outer);
    } else {
        for (int side = 0; side < 4; ++side) {
            if (widths[side] <= 0 || styles[side] == 0) continue;
            uint32_t color = colors[side];
            if (styles[side] == 2 || styles[side] == 3) {
                CGContextSaveGState(c);
                set_stroke(c, color);
                double lw = widths[side];
                CGContextSetLineWidth(c, lw);
                CGPoint p0, p1;
                if (side == 0) { p0 = CGPointMake(x, y + lw / 2); p1 = CGPointMake(x + w, y + lw / 2); }
                else if (side == 1) { p0 = CGPointMake(x + w - lw / 2, y); p1 = CGPointMake(x + w - lw / 2, y + h); }
                else if (side == 2) { p0 = CGPointMake(x, y + h - lw / 2); p1 = CGPointMake(x + w, y + h - lw / 2); }
                else { p0 = CGPointMake(x + lw / 2, y); p1 = CGPointMake(x + lw / 2, y + h); }
                if (styles[side] == 2) {
                    CGFloat dash[2] = {lw * 3, lw * 3 > 6 ? lw * 3 : 6};
                    dash[0] = lw * 2 > 4 ? lw * 2 : 4;
                    CGContextSetLineDash(c, 0, dash, 2);
                } else {
                    CGFloat dash[2] = {0.01, lw * 2};
                    CGContextSetLineCap(c, kCGLineCapRound);
                    CGContextSetLineDash(c, 0, dash, 2);
                }
                CGContextBeginPath(c);
                CGContextMoveToPoint(c, p0.x, p0.y);
                CGContextAddLineToPoint(c, p1.x, p1.y);
                CGContextStrokePath(c);
                CGContextRestoreGState(c);
                continue;
            }
            set_fill(c, color);
            if (side == 0) fill_polygon(c, CGPointMake(x, y), CGPointMake(x + w, y), CGPointMake(x + w - wr, y + wt), CGPointMake(x + wl, y + wt));
            else if (side == 1) fill_polygon(c, CGPointMake(x + w, y), CGPointMake(x + w, y + h), CGPointMake(x + w - wr, y + h - wb), CGPointMake(x + w - wr, y + wt));
            else if (side == 2) fill_polygon(c, CGPointMake(x + w, y + h), CGPointMake(x, y + h), CGPointMake(x + wl, y + h - wb), CGPointMake(x + w - wr, y + h - wb));
            else fill_polygon(c, CGPointMake(x, y + h), CGPointMake(x, y), CGPointMake(x + wl, y + wt), CGPointMake(x + wl, y + h - wb));
        }
    }
    CGContextRestoreGState(c);
}

static void draw_shadow(CGContextRef c, CGRect box, const double radii[4], const double widths[4],
                        const GustShadow *shadow) {
    CGAffineTransform ctm = CGContextGetCTM(c);
    double scale = sqrt(ctm.a * ctm.a + ctm.b * ctm.b);
    if (scale <= 0) return;
    CGRect clip = CGContextGetClipBoundingBox(c);
    CGRect big = CGRectInset(clip, -4000, -4000);
    CGContextSaveGState(c);
    double travel = fmax(0, CGRectGetMaxX(clip) - CGRectGetMinX(box)) + shadow->blur * 3 + fabs(shadow->spread) + 200;
    if (!shadow->inset) {
        double sp = shadow->spread;
        CGRect shape = CGRectMake(box.origin.x - sp, box.origin.y - sp,
                                  fmax(0, box.size.width + 2 * sp), fmax(0, box.size.height + 2 * sp));
        double rr[4];
        for (int i = 0; i < 4; ++i) rr[i] = radii[i] > 0 ? fmax(0, radii[i] + sp) : 0;
        CGContextBeginPath(c);
        CGContextAddRect(c, big);
        add_rrect(c, box, radii);
        CGContextEOClip(c);
        CGContextTranslateCTM(c, travel, 0);
        CGFloat ch[4];
        channels(shadow->color, ch);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGFloat comps[4] = {ch[0], ch[1], ch[2], ch[3]};
        CGColorRef color = CGColorCreate(space, comps);
        CGContextSetShadowWithColor(c, CGSizeMake((shadow->dx - travel) * scale, -shadow->dy * scale),
                                    shadow->blur * scale, color);
        CGColorRelease(color);
        CGColorSpaceRelease(space);
        CGContextSetRGBFillColor(c, 0, 0, 0, 1);
        CGContextBeginPath(c);
        add_rrect(c, shape, rr);
        CGContextFillPath(c);
    } else {
        double inner_radii[4];
        CGRect inner = CGRectMake(box.origin.x + widths[3], box.origin.y + widths[0],
                                  fmax(0, box.size.width - widths[1] - widths[3]),
                                  fmax(0, box.size.height - widths[0] - widths[2]));
        for (int i = 0; i < 4; ++i) inner_radii[i] = fmax(0, radii[i] - fmax(widths[0], widths[3]));
        CGContextBeginPath(c);
        add_rrect(c, inner, inner_radii);
        CGContextClip(c);
        double sp = shadow->spread;
        CGRect hole = CGRectMake(inner.origin.x + shadow->dx + sp, inner.origin.y + shadow->dy + sp,
                                 fmax(0, inner.size.width - 2 * sp), fmax(0, inner.size.height - 2 * sp));
        double hole_radii[4];
        for (int i = 0; i < 4; ++i) hole_radii[i] = fmax(0, inner_radii[i] - sp);
        CGContextTranslateCTM(c, travel, 0);
        CGFloat ch[4];
        channels(shadow->color, ch);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGFloat comps[4] = {ch[0], ch[1], ch[2], ch[3]};
        CGColorRef color = CGColorCreate(space, comps);
        CGContextSetShadowWithColor(c, CGSizeMake(-travel * scale, 0), shadow->blur * scale, color);
        CGColorRelease(color);
        CGColorSpaceRelease(space);
        CGContextSetRGBFillColor(c, 0, 0, 0, 1);
        CGContextBeginPath(c);
        CGContextAddRect(c, big);
        add_rrect(c, hole, hole_radii);
        CGContextEOFillPath(c);
    }
    CGContextRestoreGState(c);
}

static void draw_gradient(CGContextRef c, CGRect rect, const GustGradient *g) {
    if (g->count < 2) return;
    CGFloat comps[6 * 4];
    CGFloat locations[6];
    for (uint32_t i = 0; i < g->count && i < 6; ++i) {
        channels(g->colors[i], &comps[i * 4]);
        locations[i] = g->positions[i];
    }
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGGradientRef gradient = CGGradientCreateWithColorComponents(space, comps, locations, g->count);
    CGColorSpaceRelease(space);
    if (!gradient) return;
    double w = rect.size.width, h = rect.size.height;
    double dx, dy;
    if (g->corner_x != 0 && g->corner_y != 0) {
        dx = g->corner_x * h;
        dy = g->corner_y * w;
        double n = sqrt(dx * dx + dy * dy);
        if (n > 0) { dx /= n; dy /= n; }
    } else {
        double rad = g->angle * M_PI / 180.0;
        dx = sin(rad);
        dy = -cos(rad);
    }
    double length = fabs(w * dx) + fabs(h * dy);
    CGPoint center = CGPointMake(CGRectGetMidX(rect), CGRectGetMidY(rect));
    CGPoint start = CGPointMake(center.x - dx * length / 2, center.y - dy * length / 2);
    CGPoint end = CGPointMake(center.x + dx * length / 2, center.y + dy * length / 2);
    CGContextDrawLinearGradient(c, gradient, start, end,
        kCGGradientDrawsBeforeStartLocation | kCGGradientDrawsAfterEndLocation);
    CGGradientRelease(gradient);
}

void gust_canvas_box(void *canvas, const GustBox *box, const GustShadow *shadows, size_t shadow_count,
                     const GustGradient *gradient) {
    CGContextRef c = canvas;
    CGRect rect = CGRectMake(box->x, box->y, box->w, box->h);
    if (rect.size.width <= 0 || rect.size.height <= 0) return;
    for (size_t i = shadow_count; i > 0; --i) {
        if (!shadows[i - 1].inset) draw_shadow(c, rect, box->radii, box->widths, &shadows[i - 1]);
    }
    if ((box->background & 255) != 0) {
        set_fill(c, box->background);
        CGContextBeginPath(c);
        add_rrect(c, rect, box->radii);
        CGContextFillPath(c);
    }
    if (gradient && gradient->count >= 2) {
        CGContextSaveGState(c);
        CGContextBeginPath(c);
        add_rrect(c, rect, box->radii);
        CGContextClip(c);
        draw_gradient(c, rect, gradient);
        CGContextRestoreGState(c);
    }
    for (size_t i = shadow_count; i > 0; --i) {
        if (shadows[i - 1].inset) draw_shadow(c, rect, box->radii, box->widths, &shadows[i - 1]);
    }
    draw_ring(c, rect, box->radii, box->widths, box->colors, box->styles);
}

void gust_canvas_clip_push(void *canvas, double x, double y, double w, double h, const double radii[4]) {
    CGContextRef c = canvas;
    CGContextSaveGState(c);
    CGContextBeginPath(c);
    add_rrect(c, CGRectMake(x, y, fmax(0, w), fmax(0, h)), radii);
    CGContextClip(c);
}

void gust_canvas_clip_pop(void *canvas) {
    CGContextRestoreGState(canvas);
}

void gust_canvas_opacity_push(void *canvas, double alpha) {
    CGContextRef c = canvas;
    CGContextSaveGState(c);
    CGContextSetAlpha(c, alpha);
    CGContextBeginTransparencyLayer(c, NULL);
}

void gust_canvas_opacity_pop(void *canvas) {
    CGContextRef c = canvas;
    CGContextEndTransparencyLayer(c);
    CGContextRestoreGState(c);
}

// Decodes PNG, JPEG, GIF or similar bytes into straight RGBA. The caller frees
// the result with gust_image_free. Returns NULL on failure or when the image
// is larger than max_pixels.
uint8_t *gust_image_decode(const uint8_t *bytes, size_t length, size_t max_pixels,
                           uint32_t *width, uint32_t *height) {
    @autoreleasepool {
        CFDataRef data = CFDataCreate(NULL, bytes, (CFIndex)length);
        if (!data) return NULL;
        CGImageSourceRef source = CGImageSourceCreateWithData(data, NULL);
        CFRelease(data);
        if (!source) return NULL;
        CGImageRef image = CGImageSourceGetCount(source) > 0 ? CGImageSourceCreateImageAtIndex(source, 0, NULL) : NULL;
        CFRelease(source);
        if (!image) return NULL;
        size_t w = CGImageGetWidth(image), h = CGImageGetHeight(image);
        if (w == 0 || h == 0 || w > 16384 || h > 16384 || w * h > max_pixels) {
            CGImageRelease(image);
            return NULL;
        }
        uint8_t *pixels = calloc(w * h, 4);
        if (!pixels) {
            CGImageRelease(image);
            return NULL;
        }
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef context = CGBitmapContextCreate(pixels, w, h, 8, w * 4, space,
            kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(space);
        if (!context) {
            free(pixels);
            CGImageRelease(image);
            return NULL;
        }
        CGContextDrawImage(context, CGRectMake(0, 0, w, h), image);
        CGContextRelease(context);
        CGImageRelease(image);
        // Convert premultiplied to straight alpha.
        for (size_t i = 0; i < w * h * 4; i += 4) {
            unsigned a = pixels[i + 3];
            if (a != 0 && a != 255) {
                pixels[i] = (uint8_t)fmin(255, (pixels[i] * 255 + a / 2) / a);
                pixels[i + 1] = (uint8_t)fmin(255, (pixels[i + 1] * 255 + a / 2) / a);
                pixels[i + 2] = (uint8_t)fmin(255, (pixels[i + 2] * 255 + a / 2) / a);
            }
        }
        *width = (uint32_t)w;
        *height = (uint32_t)h;
        return pixels;
    }
}

void gust_image_free(uint8_t *pixels) {
    free(pixels);
}

// Ascent, descent and leading of the font a text run would use.
void gust_font_metrics(double size, uint32_t flags, double out[3]) {
    @autoreleasepool {
        unsigned family = (flags >> 3) & 3;
        CTFontRef font;
        if (family == 0) {
            font = CTFontCreateWithName(CFSTR("Times"), size, NULL);
        } else if (family == 2) {
            font = CTFontCreateWithName(CFSTR("Menlo"), size, NULL);
        } else {
            font = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, size, NULL);
        }
        if (!font) {
            out[0] = size * 0.9;
            out[1] = size * 0.25;
            out[2] = 0;
            return;
        }
        CTFontSymbolicTraits traits = ((flags & 1) ? kCTFontBoldTrait : 0) | ((flags & 2) ? kCTFontItalicTrait : 0);
        if (traits) {
            CTFontRef styled = CTFontCreateCopyWithSymbolicTraits(font, size, NULL, traits, traits);
            if (styled) {
                CFRelease(font);
                font = styled;
            }
        }
        out[0] = CTFontGetAscent(font);
        out[1] = CTFontGetDescent(font);
        out[2] = CTFontGetLeading(font);
        CFRelease(font);
    }
}
