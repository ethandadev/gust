#import <CoreGraphics/CoreGraphics.h>

#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint32_t kind;
    double points[6];
} GustVectorSegment;

typedef struct {
    uint32_t fill;
    uint32_t stroke;
    uint32_t join;
    uint32_t cap;
    uint32_t evenOdd;
    double strokeWidth;
} GustVectorStyle;

static void setColor(CGContextRef context, uint32_t color, bool stroke) {
    CGFloat red = ((color >> 24) & 255) / 255.0;
    CGFloat green = ((color >> 16) & 255) / 255.0;
    CGFloat blue = ((color >> 8) & 255) / 255.0;
    CGFloat alpha = (color & 255) / 255.0;
    if (stroke) {
        CGContextSetRGBStrokeColor(context, red, green, blue, alpha);
    } else {
        CGContextSetRGBFillColor(context, red, green, blue, alpha);
    }
}

void gust_vector_begin(void *canvas, double x, double y, double width, double height,
                       double opacity) {
    CGContextRef context = canvas;
    CGContextSaveGState(context);
    CGContextClipToRect(context, CGRectMake(x, y, width, height));
    CGContextTranslateCTM(context, x, y);
    if (opacity < 1.0) {
        CGContextSetAlpha(context, opacity);
        CGContextBeginTransparencyLayer(context, NULL);
    }
}

void gust_vector_end(void *canvas, double opacity) {
    CGContextRef context = canvas;
    if (opacity < 1.0) {
        CGContextEndTransparencyLayer(context);
    }
    CGContextRestoreGState(context);
}

void gust_vector_draw(void *canvas, const GustVectorSegment *segments, size_t count,
                      const double matrix[6], const GustVectorStyle *style) {
    CGContextRef context = canvas;
    bool fill = (style->fill & 255) != 0;
    bool stroke = (style->stroke & 255) != 0 && style->strokeWidth > 0;
    if (!fill && !stroke) {
        return;
    }

    CGContextSaveGState(context);
    CGContextConcatCTM(context, CGAffineTransformMake(matrix[0], matrix[1], matrix[2],
        matrix[3], matrix[4], matrix[5]));
    CGContextBeginPath(context);
    for (size_t index = 0; index < count; ++index) {
        const GustVectorSegment *segment = &segments[index];
        const double *p = segment->points;
        switch (segment->kind) {
            case 0: CGContextMoveToPoint(context, p[0], p[1]); break;
            case 1: CGContextAddLineToPoint(context, p[0], p[1]); break;
            case 2: CGContextAddQuadCurveToPoint(context, p[0], p[1], p[2], p[3]); break;
            case 3: CGContextAddCurveToPoint(context, p[0], p[1], p[2], p[3], p[4], p[5]); break;
            case 4: CGContextClosePath(context); break;
            case 5: CGContextAddRect(context, CGRectMake(p[0], p[1], p[2], p[3])); break;
            case 6: CGContextAddEllipseInRect(context, CGRectMake(p[0], p[1], p[2], p[3])); break;
            case 7: {
                CGPathRef shape = CGPathCreateWithRoundedRect(CGRectMake(p[0], p[1], p[2], p[3]),
                    p[4], p[5], NULL);
                if (shape) {
                    CGContextAddPath(context, shape);
                    CGPathRelease(shape);
                }
                break;
            }
        }
    }
    if (fill) {
        setColor(context, style->fill, false);
    }
    if (stroke) {
        setColor(context, style->stroke, true);
        CGContextSetLineWidth(context, style->strokeWidth);
        CGContextSetLineJoin(context, (CGLineJoin)style->join);
        CGContextSetLineCap(context, (CGLineCap)style->cap);
        CGContextSetMiterLimit(context, 4.0);
    }
    CGPathDrawingMode mode;
    if (fill && stroke) {
        mode = style->evenOdd ? kCGPathEOFillStroke : kCGPathFillStroke;
    } else if (fill) {
        mode = style->evenOdd ? kCGPathEOFill : kCGPathFill;
    } else {
        mode = kCGPathStroke;
    }
    CGContextDrawPath(context, mode);
    CGContextRestoreGState(context);
}
