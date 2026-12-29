#import "SanceNative.h"

static BOOL contains(CGRect r, CGPoint p) {
    return p.x >= CGRectGetMinX(r) && p.y >= CGRectGetMinY(r) && p.x < CGRectGetMaxX(r) &&
           p.y < CGRectGetMaxY(r);
}
static CGFloat clamp(CGFloat v, CGFloat lo, CGFloat hi) { return MAX(lo, MIN(v, hi)); }
static id attribute(AXUIElementRef item, CFStringRef key) {
    CFTypeRef value = NULL;
    AXUIElementCopyAttributeValue(item, key, &value);
    return CFBridgingRelease(value);
}
// AX can wait on an unresponsive app. Run only on a worker, with bounded depth.
static NSArray *controls(pid_t pid, CGPoint p, CGRect limit) {
    AXUIElementRef app = AXUIElementCreateApplication(pid), element = NULL;
    AXUIElementSetMessagingTimeout(app, 0.06);
    AXUIElementCopyElementAtPosition(app, p.x, p.y, &element);
    CFRelease(app);
    id node = CFBridgingRelease(element);
    NSMutableArray *rects = [NSMutableArray array];
    for (int i = 0; i < 7 && node; i++) {
        AXUIElementRef item = (__bridge AXUIElementRef)node;
        AXUIElementSetMessagingTimeout(item, 0.04);
        id pos = attribute(item, kAXPositionAttribute), size = attribute(item, kAXSizeAttribute);
        CGRect r;
        if (pos && size && CFGetTypeID((__bridge CFTypeRef)pos) == AXValueGetTypeID() &&
            CFGetTypeID((__bridge CFTypeRef)size) == AXValueGetTypeID() &&
            AXValueGetValue((__bridge AXValueRef)pos, kAXValueCGPointType, &r.origin) &&
            AXValueGetValue((__bridge AXValueRef)size, kAXValueCGSizeType, &r.size) && contains(r, p) &&
            CGRectContainsRect(limit, r) && !CGRectEqualToRect(limit, r)) {
            NSValue *value = [NSValue valueWithRect:r];
            if (![rects containsObject:value])
                [rects addObject:value];
        }
        node = attribute(item, kAXParentAttribute);
    }
    return rects;
}

typedef NS_ENUM(NSInteger, SNTool) {
    SNToolNone = 0,
    SNToolRect = 1,
    SNToolArrow = 2,
    SNToolPen = 3,
    SNToolMosaic = 4,
    SNToolText = 5,
};

typedef NS_ENUM(NSInteger, SNRedactStyle) {
    SNRedactMosaic = 0,  // Quantized + dithered coarse mosaic (anti-Depix)
    SNRedactFrosted = 1, // Downsampled + quantized + multi-pass frosted blur + grain
    SNRedactSolid = 2,   // Irreversible opaque fill
};

@interface SNAnnotation : NSObject
@property SNTool kind;
@property SNRedactStyle redactStyle;
@property NSInteger sizeIndex, colorIndex;
@property CGFloat redactStrength;
@property CGPoint start, end;
@property BOOL mosaicRect;
@property(strong) NSMutableArray<NSValue *> *points;
@property(copy) NSString *text;
@property(strong) NSImage *cachedFrosted;
@property CGRect cachedBounds;
@end
@implementation SNAnnotation
@end

static NSColor *paletteColor(NSInteger index) {
    static NSArray<NSColor *> *colors;
    if (!colors) {
        colors = @[
            [NSColor colorWithSRGBRed:0.94 green:0.27 blue:0.27 alpha:1.0],
            [NSColor colorWithSRGBRed:0.96 green:0.62 blue:0.04 alpha:1.0],
            [NSColor colorWithSRGBRed:0.13 green:0.77 blue:0.37 alpha:1.0],
            [NSColor colorWithSRGBRed:0.23 green:0.51 blue:0.96 alpha:1.0],
            [NSColor colorWithSRGBRed:1.00 green:1.00 blue:1.00 alpha:1.0],
            [NSColor colorWithSRGBRed:0.09 green:0.09 blue:0.10 alpha:1.0],
        ];
    }
    NSInteger clamped = MAX(0, MIN(index, (NSInteger)colors.count - 1));
    return colors[clamped];
}

static NSColor *solidRedactColor(NSInteger sizeIndex) {
    static NSArray<NSColor *> *shades;
    if (!shades) {
        shades = @[
            [NSColor colorWithSRGBRed:0.08 green:0.08 blue:0.09 alpha:1.0],
            [NSColor colorWithSRGBRed:0.38 green:0.39 blue:0.42 alpha:1.0],
            [NSColor colorWithSRGBRed:0.95 green:0.95 blue:0.96 alpha:1.0],
        ];
    }
    return shades[MAX(0, MIN(sizeIndex, 2))];
}

static CGFloat strokeWidthFor(NSInteger sizeIndex) {
    const CGFloat widths[3] = {2.0, 3.5, 6.0};
    return widths[MAX(0, MIN(sizeIndex, 2))];
}
static CGFloat fontSizeFor(NSInteger sizeIndex) {
    const CGFloat sizes[3] = {15.0, 20.0, 28.0};
    return sizes[MAX(0, MIN(sizeIndex, 2))];
}
// Coarse block/cell sizes driven by continuous strength [0.20..1.00] (default 0.55)
// to prevent Depix / super-resolution text reconstruction even at the lowest setting.
static CGFloat mosaicBlockForStrength(CGFloat strength) {
    CGFloat s = clamp(strength, 0.20, 1.00);
    return round(10.0 + (s - 0.20) * 25.0); // 10..30 pt (default 0.55 -> ~19 pt)
}
static CGFloat mosaicBrushRadiusForStrength(CGFloat strength) {
    CGFloat s = clamp(strength, 0.20, 1.00);
    return round(14.0 + (s - 0.20) * 28.0); // 14..36 pt
}
static CGFloat frostedCellForStrength(CGFloat strength) {
    CGFloat s = clamp(strength, 0.20, 1.00);
    return round(9.0 + (s - 0.20) * 24.0); // 9..28 pt (default 0.55 -> ~17 pt)
}

static uint32_t mixHash(int64_t a, int64_t b, uint32_t salt) {
    uint32_t x = (uint32_t)(a * 374761393LL) ^ (uint32_t)(b * 668265263LL) ^ (salt * 2246822519U);
    x = (x ^ (x >> 13)) * 1274126177U;
    return x ^ (x >> 16);
}

static uint8_t quantizeAndDither(double channel, uint32_t h, int step, int jitter) {
    int q = ((int)llround(channel) / step) * step + step / 2;
    int delta = (int)(h % (uint32_t)(jitter * 2 + 1)) - jitter;
    int v = q + delta;
    return (uint8_t)MAX(0, MIN(255, v));
}

static NSDictionary *pillAttrs(BOOL mono, CGFloat size, NSColor *color) {
    NSMutableParagraphStyle *style = [NSMutableParagraphStyle new];
    style.alignment = NSTextAlignmentCenter;
    style.lineBreakMode = NSLineBreakByTruncatingTail;
    NSFont *font = mono ? [NSFont monospacedSystemFontOfSize:size weight:NSFontWeightMedium]
                        : [NSFont systemFontOfSize:size weight:NSFontWeightMedium];
    return @{
        NSFontAttributeName : font,
        NSForegroundColorAttributeName : color ?: NSColor.whiteColor,
        NSParagraphStyleAttributeName : style
    };
}

static void drawText(NSString *s, CGRect r, NSDictionary *attrs) {
    CGSize sz = [s sizeWithAttributes:attrs];
    CGRect box = NSMakeRect(r.origin.x + 6, r.origin.y + (r.size.height - sz.height) / 2,
                            MAX(0, r.size.width - 12), sz.height + 2);
    [s drawInRect:box withAttributes:attrs];
}

static void plate(CGRect r, CGFloat radius) {
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:r xRadius:radius yRadius:radius];
    [[NSColor colorWithWhite:0.09 alpha:0.95] setFill];
    [path fill];
    [[NSColor colorWithWhite:1.0 alpha:0.16] setStroke];
    path.lineWidth = 1;
    [path stroke];
}

static void drawSymbolTinted(NSString *name, CGRect box, CGFloat pt, NSColor *tint) {
    NSImage *base = SNSymbol(name, pt, NSFontWeightMedium);
    if (!base && [name isEqual:@"checkerboard.rectangle"])
        base = SNSymbol(@"squareshape.split.2x2", pt, NSFontWeightMedium);
    if (!base && [name isEqual:@"aqi.medium"])
        base = SNSymbol(@"circle.dotted", pt, NSFontWeightMedium);
    if (!base)
        return;
    NSImage *tinted = [base copy];
    tinted.template = NO;
    [tinted lockFocus];
    [tint set];
    NSRectFillUsingOperation(NSMakeRect(0, 0, tinted.size.width, tinted.size.height),
                             NSCompositingOperationSourceAtop);
    [tinted unlockFocus];
    CGSize sz = tinted.size;
    CGRect dst = NSMakeRect(round(NSMidX(box) - sz.width / 2), round(NSMidY(box) - sz.height / 2),
                            sz.width, sz.height);
    [tinted drawInRect:dst
              fromRect:NSZeroRect
             operation:NSCompositingOperationSourceOver
              fraction:1
        respectFlipped:YES
                 hints:nil];
}

static CGPoint handle(CGRect r, int i) {
    return CGPointMake(NSMinX(r) + i % 3 * r.size.width / 2, NSMinY(r) + i / 3 * r.size.height / 2);
}

static const CGFloat kBarCell = 32.0;
static const CGFloat kBarPad = 4.0;
static const CGFloat kBarGap = 7.0;
static const CGFloat kBarH = 34.0;
static const NSInteger kBarCount = 11;
static const CGFloat kBarW = kBarPad * 2 + kBarCell * kBarCount + kBarGap * 2;
static const CGFloat kSubH = 28.0;

@interface SNOverlay : NSView <NSTextFieldDelegate>
@property(weak) SNCaptureSession *capture;
@property(strong) NSImage *image;
@property(strong) NSData *data;
@property CGSize pixels;
@property CGRect screen, work, initial, bar, subBar, sliderRect;
@property CGPoint start;
@property int drag;
@property NSInteger hoveredAction;
@property(copy) NSString *hoveredSubTip;
@property CGRect hoveredSubRect;
@property BOOL down, draggingSlider;
@property(strong) SNAnnotation *draft;
@property(strong) NSTextField *textEditor;
@property CGPoint textAnchor;
@property(copy) NSArray<NSValue *> *parents;
@property NSInteger depth;
@property double latchX, latchY;
- (void)commitTextEditor;
- (void)cancelTextEditor;
@end

static void sampleMeanRGB(SNCaptureSession *session, CGRect cellRect, double *outR, double *outG,
                          double *outB) {
    CGPoint mid = CGPointMake(CGRectGetMidX(cellRect), CGRectGetMidY(cellRect));
    SNOverlay *owner = nil;
    for (NSPanel *panel in session.panels) {
        SNOverlay *v = (SNOverlay *)panel.contentView;
        if (contains(v.screen, mid)) {
            owner = v;
            break;
        }
    }
    if (!owner || !owner.data.length || owner.pixels.width <= 0 || owner.pixels.height <= 0) {
        *outR = *outG = *outB = 128.0;
        return;
    }
    CGFloat sx = owner.pixels.width / owner.screen.size.width;
    CGFloat sy = owner.pixels.height / owner.screen.size.height;
    const uint8_t *bytes = (const uint8_t *)owner.data.bytes;
    NSInteger pw = (NSInteger)owner.pixels.width;
    NSInteger ph = (NSInteger)owner.pixels.height;
    double rSum = 0, gSum = 0, bSum = 0;
    int count = 0;
    const CGFloat offsets[3] = {0.2, 0.5, 0.8};
    for (int iy = 0; iy < 3; iy++) {
        for (int ix = 0; ix < 3; ix++) {
            CGFloat gx = cellRect.origin.x + cellRect.size.width * offsets[ix];
            CGFloat gy = cellRect.origin.y + cellRect.size.height * offsets[iy];
            NSInteger px = clamp(floor((gx - owner.screen.origin.x) * sx), 0, pw - 1);
            NSInteger py = clamp(floor((gy - owner.screen.origin.y) * sy), 0, ph - 1);
            const uint8_t *p = bytes + 4 * (py * pw + px);
            bSum += p[0];
            gSum += p[1];
            rSum += p[2];
            count++;
        }
    }
    *outR = rSum / count;
    *outG = gSum / count;
    *outB = bSum / count;
}

static CGRect redactBounds(SNAnnotation *ann) {
    if (ann.mosaicRect) {
        return CGRectStandardize(
            CGRectMake(ann.start.x, ann.start.y, ann.end.x - ann.start.x, ann.end.y - ann.start.y));
    }
    if (!ann.points.count)
        return CGRectZero;
    CGFloat rad = mosaicBrushRadiusForStrength(ann.redactStrength);
    CGPoint first = ann.points.firstObject.pointValue;
    CGFloat minX = first.x, maxX = first.x, minY = first.y, maxY = first.y;
    for (NSValue *val in ann.points) {
        CGPoint p = val.pointValue;
        minX = MIN(minX, p.x);
        maxX = MAX(maxX, p.x);
        minY = MIN(minY, p.y);
        maxY = MAX(maxY, p.y);
    }
    return CGRectMake(minX - rad, minY - rad, (maxX - minX) + rad * 2, (maxY - minY) + rad * 2);
}

static NSBezierPath *redactClipPath(SNAnnotation *ann, CGPoint origin) {
    if (ann.mosaicRect) {
        CGRect r = CGRectStandardize(CGRectMake(ann.start.x - origin.x, ann.start.y - origin.y,
                                                ann.end.x - ann.start.x, ann.end.y - ann.start.y));
        return [NSBezierPath bezierPathWithRect:r];
    }
    CGFloat rad = mosaicBrushRadiusForStrength(ann.redactStrength);
    NSBezierPath *path = [NSBezierPath bezierPath];
    for (NSUInteger i = 0; i < ann.points.count; i++) {
        CGPoint p0 = ann.points[i].pointValue;
        CGPoint p1 = i + 1 < ann.points.count ? ann.points[i + 1].pointValue : p0;
        CGFloat dist = hypot(p1.x - p0.x, p1.y - p0.y);
        NSInteger steps = MAX(1, (NSInteger)ceil(dist / MAX(4.0, rad * 0.35)));
        for (NSInteger s = 0; s <= steps; s++) {
            CGFloat t = steps > 0 ? (CGFloat)s / steps : 0;
            CGFloat px = p0.x + (p1.x - p0.x) * t - origin.x;
            CGFloat py = p0.y + (p1.y - p0.y) * t - origin.y;
            [path appendBezierPathWithOvalInRect:NSMakeRect(px - rad, py - rad, rad * 2, rad * 2)];
        }
    }
    return path;
}

static void drawAntiReverseMosaic(SNAnnotation *ann, SNCaptureSession *session, CGPoint origin) {
    CGFloat block = mosaicBlockForStrength(ann.redactStrength);
    NSMutableSet<NSString *> *cells = [NSMutableSet set];
    if (ann.mosaicRect) {
        CGRect rect = CGRectStandardize(
            CGRectMake(ann.start.x, ann.start.y, ann.end.x - ann.start.x, ann.end.y - ann.start.y));
        if (CGRectIsEmpty(rect))
            return;
        NSInteger x0 = (NSInteger)floor(CGRectGetMinX(rect) / block);
        NSInteger x1 = (NSInteger)floor((CGRectGetMaxX(rect) - 0.01) / block);
        NSInteger y0 = (NSInteger)floor(CGRectGetMinY(rect) / block);
        NSInteger y1 = (NSInteger)floor((CGRectGetMaxY(rect) - 0.01) / block);
        for (NSInteger cy = y0; cy <= y1; cy++) {
            for (NSInteger cx = x0; cx <= x1; cx++) {
                [cells addObject:[NSString stringWithFormat:@"%ld,%ld", (long)cx, (long)cy]];
            }
        }
    } else {
        CGFloat rad = mosaicBrushRadiusForStrength(ann.redactStrength);
        NSArray<NSValue *> *pts = ann.points;
        for (NSUInteger i = 0; i < pts.count; i++) {
            CGPoint p0 = pts[i].pointValue;
            CGPoint p1 = i + 1 < pts.count ? pts[i + 1].pointValue : p0;
            CGFloat dist = hypot(p1.x - p0.x, p1.y - p0.y);
            NSInteger steps = MAX(1, (NSInteger)ceil(dist / (block * 0.45)));
            for (NSInteger s = 0; s <= steps; s++) {
                CGFloat t = steps > 0 ? (CGFloat)s / steps : 0;
                CGFloat px = p0.x + (p1.x - p0.x) * t;
                CGFloat py = p0.y + (p1.y - p0.y) * t;
                NSInteger x0 = (NSInteger)floor((px - rad) / block);
                NSInteger x1 = (NSInteger)floor((px + rad) / block);
                NSInteger y0 = (NSInteger)floor((py - rad) / block);
                NSInteger y1 = (NSInteger)floor((py + rad) / block);
                for (NSInteger cy = y0; cy <= y1; cy++) {
                    for (NSInteger cx = x0; cx <= x1; cx++) {
                        CGFloat mx = (cx + 0.5) * block;
                        CGFloat my = (cy + 0.5) * block;
                        if (hypot(mx - px, my - py) <= rad + block * 0.35) {
                            [cells addObject:[NSString stringWithFormat:@"%ld,%ld", (long)cx, (long)cy]];
                        }
                    }
                }
            }
        }
    }
    [NSGraphicsContext saveGraphicsState];
    if (ann.mosaicRect) {
        CGRect clip = CGRectStandardize(CGRectMake(ann.start.x - origin.x, ann.start.y - origin.y,
                                                   ann.end.x - ann.start.x, ann.end.y - ann.start.y));
        NSRectClip(clip);
    }
    uint32_t salt = (uint32_t)(session.session ^ 0x9E3779B9U);
    for (NSString *key in cells) {
        NSArray<NSString *> *parts = [key componentsSeparatedByString:@","];
        NSInteger cx = parts[0].integerValue;
        NSInteger cy = parts[1].integerValue;
        CGRect globalCell = CGRectMake(cx * block, cy * block, block, block);
        double r = 0, g = 0, b = 0;
        sampleMeanRGB(session, globalCell, &r, &g, &b);
        // Quantize mean RGB and add per-cell hash dithering to erase exact sub-character luminance averages.
        uint32_t h1 = mixHash(cx, cy, salt);
        uint32_t h2 = mixHash(cx, cy, salt ^ 0x51F2A3U);
        uint32_t h3 = mixHash(cx, cy, salt ^ 0xC4B71DU);
        uint8_t qr = quantizeAndDither(r, h1, 24, 14);
        uint8_t qg = quantizeAndDither(g, h2, 24, 14);
        uint8_t qb = quantizeAndDither(b, h3, 24, 14);
        [[NSColor colorWithSRGBRed:qr / 255.0 green:qg / 255.0 blue:qb / 255.0 alpha:1.0] setFill];
        NSRectFill(CGRectOffset(globalCell, -origin.x, -origin.y));
    }
    [NSGraphicsContext restoreGraphicsState];
}

// Anti-reversal frosted blur: severe downsampling + quantization + multi-pass blur + frosted grain.
static NSImage *buildFrostedImage(SNCaptureSession *session, CGRect bounds, CGFloat strength) {
    if (CGRectIsEmpty(bounds) || bounds.size.width < 2 || bounds.size.height < 2)
        return nil;
    CGFloat cell = frostedCellForStrength(strength);
    // 1. Sample onto a coarse grid (irrecoverably discards character-scale detail).
    NSInteger gw = MAX(2, (NSInteger)ceil(bounds.size.width / cell) + 2);
    NSInteger gh = MAX(2, (NSInteger)ceil(bounds.size.height / cell) + 2);
    gw = MIN(gw, 180);
    gh = MIN(gh, 180);
    NSMutableData *gridA = [NSMutableData dataWithLength:(size_t)(gw * gh * 3) * sizeof(double)];
    NSMutableData *gridB = [NSMutableData dataWithLength:(size_t)(gw * gh * 3) * sizeof(double)];
    double *a = (double *)gridA.mutableBytes;
    double *b = (double *)gridB.mutableBytes;
    uint32_t salt = (uint32_t)(session.session ^ 0xA511E9B3U);
    for (NSInteger y = 0; y < gh; y++) {
        for (NSInteger x = 0; x < gw; x++) {
            CGRect sampleRect = CGRectMake(bounds.origin.x + (x - 1) * cell,
                                           bounds.origin.y + (y - 1) * cell, cell, cell);
            double r = 0, g = 0, bl = 0;
            sampleMeanRGB(session, sampleRect, &r, &g, &bl);
            uint32_t h = mixHash(x + (NSInteger)floor(bounds.origin.x / cell),
                                 y + (NSInteger)floor(bounds.origin.y / cell), salt);
            size_t idx = (size_t)(y * gw + x) * 3;
            a[idx + 0] = quantizeAndDither(r, h, 20, 12);
            a[idx + 1] = quantizeAndDither(g, h >> 5, 20, 12);
            a[idx + 2] = quantizeAndDither(bl, h >> 10, 20, 12);
        }
    }
    // 2. Separable box-blur passes on the coarse grid (2 passes normally, 3 passes at high strength).
    int passes = strength >= 0.75 ? 3 : 2;
    for (int pass = 0; pass < passes; pass++) {
        // Horizontal
        for (NSInteger y = 0; y < gh; y++) {
            for (NSInteger x = 0; x < gw; x++) {
                double sr = 0, sg = 0, sb = 0;
                int cnt = 0;
                for (NSInteger dx = -2; dx <= 2; dx++) {
                    NSInteger xx = MAX(0, MIN(gw - 1, x + dx));
                    size_t si = (size_t)(y * gw + xx) * 3;
                    sr += a[si];
                    sg += a[si + 1];
                    sb += a[si + 2];
                    cnt++;
                }
                size_t di = (size_t)(y * gw + x) * 3;
                b[di] = sr / cnt;
                b[di + 1] = sg / cnt;
                b[di + 2] = sb / cnt;
            }
        }
        // Vertical
        for (NSInteger y = 0; y < gh; y++) {
            for (NSInteger x = 0; x < gw; x++) {
                double sr = 0, sg = 0, sb = 0;
                int cnt = 0;
                for (NSInteger dy = -2; dy <= 2; dy++) {
                    NSInteger yy = MAX(0, MIN(gh - 1, y + dy));
                    size_t si = (size_t)(yy * gw + x) * 3;
                    sr += b[si];
                    sg += b[si + 1];
                    sb += b[si + 2];
                    cnt++;
                }
                size_t di = (size_t)(y * gw + x) * 3;
                a[di] = sr / cnt;
                a[di + 1] = sg / cnt;
                a[di + 2] = sb / cnt;
            }
        }
    }
    // 3. Upsample smoothly into a fine frosted texture with micro film-grain noise.
    NSInteger outW = MAX(4, MIN(480, (NSInteger)ceil(bounds.size.width * 0.5)));
    NSInteger outH = MAX(4, MIN(480, (NSInteger)ceil(bounds.size.height * 0.5)));
    NSMutableData *rgba = [NSMutableData dataWithLength:(size_t)(outW * outH * 4)];
    uint8_t *dst = (uint8_t *)rgba.mutableBytes;
    for (NSInteger py = 0; py < outH; py++) {
        double fy = ((double)py + 0.5) * (double)(gh - 2) / (double)outH + 1.0;
        NSInteger y0 = MAX(0, MIN(gh - 2, (NSInteger)floor(fy)));
        double ty = clamp(fy - y0, 0.0, 1.0);
        for (NSInteger px = 0; px < outW; px++) {
            double fx = ((double)px + 0.5) * (double)(gw - 2) / (double)outW + 1.0;
            NSInteger x0 = MAX(0, MIN(gw - 2, (NSInteger)floor(fx)));
            double tx = clamp(fx - x0, 0.0, 1.0);
            size_t i00 = (size_t)(y0 * gw + x0) * 3;
            size_t i10 = (size_t)(y0 * gw + (x0 + 1)) * 3;
            size_t i01 = (size_t)((y0 + 1) * gw + x0) * 3;
            size_t i11 = (size_t)((y0 + 1) * gw + (x0 + 1)) * 3;
            uint32_t grainHash = mixHash(px, py, salt ^ 0x7711U);
            int grain = (int)(grainHash % 17U) - 8;
            double ch[3];
            for (int c = 0; c < 3; c++) {
                double top = a[i00 + c] * (1.0 - tx) + a[i10 + c] * tx;
                double bot = a[i01 + c] * (1.0 - tx) + a[i11 + c] * tx;
                // Gentle frosted veil + fine micro grain
                ch[c] = (top * (1.0 - ty) + bot * ty) * 0.94 + 245.0 * 0.06 + grain;
            }
            size_t di = (size_t)(py * outW + px) * 4;
            dst[di + 0] = (uint8_t)MAX(0, MIN(255, (int)llround(ch[0])));
            dst[di + 1] = (uint8_t)MAX(0, MIN(255, (int)llround(ch[1])));
            dst[di + 2] = (uint8_t)MAX(0, MIN(255, (int)llround(ch[2])));
            dst[di + 3] = 255;
        }
    }
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)rgba);
    CGImageRef cg = CGImageCreate((size_t)outW, (size_t)outH, 8, 32, (size_t)outW * 4, space,
                                  kCGBitmapByteOrderDefault | kCGImageAlphaNoneSkipLast, provider, NULL,
                                  true, kCGRenderingIntentDefault);
    CGColorSpaceRelease(space);
    CGDataProviderRelease(provider);
    if (!cg)
        return nil;
    NSImage *img = [[NSImage alloc] initWithCGImage:cg size:bounds.size];
    CGImageRelease(cg);
    return img;
}

static void drawFrosted(SNAnnotation *ann, SNCaptureSession *session, CGPoint origin) {
    CGRect bounds = redactBounds(ann);
    if (CGRectIsEmpty(bounds) || bounds.size.width < 2 || bounds.size.height < 2)
        return;
    if (!ann.cachedFrosted || !CGRectEqualToRect(ann.cachedBounds, bounds)) {
        ann.cachedFrosted = buildFrostedImage(session, bounds, ann.redactStrength);
        ann.cachedBounds = bounds;
    }
    if (!ann.cachedFrosted)
        return;
    [NSGraphicsContext saveGraphicsState];
    [redactClipPath(ann, origin) addClip];
    NSGraphicsContext.currentContext.imageInterpolation = NSImageInterpolationHigh;
    [ann.cachedFrosted drawInRect:CGRectOffset(bounds, -origin.x, -origin.y)
                         fromRect:NSZeroRect
                        operation:NSCompositingOperationSourceOver
                         fraction:1.0
                   respectFlipped:YES
                            hints:nil];
    [NSGraphicsContext restoreGraphicsState];
}

static void drawSolidRedact(SNAnnotation *ann, CGPoint origin) {
    CGRect bounds = redactBounds(ann);
    if (CGRectIsEmpty(bounds))
        return;
    [solidRedactColor(ann.sizeIndex) setFill];
    [redactClipPath(ann, origin) fill];
}

static void drawAnnotation(SNAnnotation *ann, SNCaptureSession *session, CGPoint origin) {
    NSColor *color = paletteColor(ann.colorIndex);
    CGFloat width = strokeWidthFor(ann.sizeIndex);
    switch (ann.kind) {
    case SNToolRect: {
        CGRect r = CGRectStandardize(CGRectMake(ann.start.x - origin.x, ann.start.y - origin.y,
                                                ann.end.x - ann.start.x, ann.end.y - ann.start.y));
        if (CGRectIsEmpty(r))
            return;
        [color setStroke];
        NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:r xRadius:2 yRadius:2];
        path.lineWidth = width;
        [path stroke];
        break;
    }
    case SNToolArrow: {
        CGPoint a = CGPointMake(ann.start.x - origin.x, ann.start.y - origin.y);
        CGPoint b = CGPointMake(ann.end.x - origin.x, ann.end.y - origin.y);
        CGFloat len = hypot(b.x - a.x, b.y - a.y);
        if (len < 2)
            return;
        CGFloat headLen = MIN(len * 0.65, 11.0 + width * 2.4);
        CGFloat headHalf = headLen * 0.42;
        CGFloat angle = atan2(b.y - a.y, b.x - a.x);
        CGPoint shaftEnd = CGPointMake(b.x - cos(angle) * (headLen * 0.72),
                                       b.y - sin(angle) * (headLen * 0.72));
        [color setStroke];
        [color setFill];
        NSBezierPath *shaft = [NSBezierPath bezierPath];
        shaft.lineWidth = width;
        shaft.lineCapStyle = NSLineCapStyleRound;
        [shaft moveToPoint:a];
        [shaft lineToPoint:shaftEnd];
        [shaft stroke];

        NSBezierPath *head = [NSBezierPath bezierPath];
        [head moveToPoint:b];
        [head lineToPoint:CGPointMake(b.x - headLen * cos(angle) - headHalf * sin(angle),
                                      b.y - headLen * sin(angle) + headHalf * cos(angle))];
        [head lineToPoint:CGPointMake(b.x - headLen * cos(angle) + headHalf * sin(angle),
                                      b.y - headLen * sin(angle) - headHalf * cos(angle))];
        [head closePath];
        [head fill];
        break;
    }
    case SNToolPen: {
        if (ann.points.count == 0)
            return;
        [color setStroke];
        [color setFill];
        if (ann.points.count == 1) {
            CGPoint p = ann.points.firstObject.pointValue;
            CGRect dot = NSMakeRect(p.x - origin.x - width / 2, p.y - origin.y - width / 2, width, width);
            [[NSBezierPath bezierPathWithOvalInRect:dot] fill];
            return;
        }
        NSBezierPath *path = [NSBezierPath bezierPath];
        path.lineWidth = width;
        path.lineCapStyle = NSLineCapStyleRound;
        path.lineJoinStyle = NSLineJoinStyleRound;
        CGPoint first = ann.points.firstObject.pointValue;
        [path moveToPoint:CGPointMake(first.x - origin.x, first.y - origin.y)];
        for (NSUInteger i = 1; i < ann.points.count; i++) {
            CGPoint pt = ann.points[i].pointValue;
            [path lineToPoint:CGPointMake(pt.x - origin.x, pt.y - origin.y)];
        }
        [path stroke];
        break;
    }
    case SNToolMosaic:
        if (ann.redactStyle == SNRedactFrosted)
            drawFrosted(ann, session, origin);
        else if (ann.redactStyle == SNRedactSolid)
            drawSolidRedact(ann, origin);
        else
            drawAntiReverseMosaic(ann, session, origin);
        break;
    case SNToolText: {
        if (!ann.text.length)
            return;
        NSDictionary *attrs = @{
            NSFontAttributeName : [NSFont systemFontOfSize:fontSizeFor(ann.sizeIndex)
                                                    weight:NSFontWeightSemibold],
            NSForegroundColorAttributeName : color
        };
        [ann.text drawAtPoint:CGPointMake(ann.start.x - origin.x, ann.start.y - origin.y)
               withAttributes:attrs];
        break;
    }
    default:
        break;
    }
}

@implementation SNOverlay
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self)
        _hoveredAction = -1;
    return self;
}
- (BOOL)isFlipped {
    return YES;
}
- (BOOL)acceptsFirstResponder {
    return YES;
}
- (BOOL)acceptsFirstMouse:(NSEvent *)event {
    (void)event;
    return YES;
}
- (void)refresh {
    for (NSPanel *panel in self.capture.panels)
        panel.contentView.needsDisplay = YES;
}
- (CGPoint)point:(NSEvent *)e {
    CGPoint p = [self.window convertPointToScreen:e.locationInWindow];
    return SNFlip((CGRect){p, CGSizeZero}).origin;
}
- (CGRect)barButtonRect:(NSInteger)index {
    CGFloat gap = 0;
    if (index >= 6)
        gap += kBarGap;
    if (index >= 10)
        gap += kBarGap;
    CGFloat x = self.bar.origin.x + kBarPad + index * kBarCell + gap;
    return CGRectMake(x, self.bar.origin.y + 3, kBarCell, kBarH - 6);
}
- (NSInteger)hitAction:(CGPoint)local {
    if (!self.capture.locked || self.down || !contains(self.bar, local))
        return -1;
    for (NSInteger i = 0; i < kBarCount; i++) {
        if (contains([self barButtonRect:i], local))
            return i;
    }
    return -1;
}
// Sub-bar hit test:
// For Mosaic tool: [3 style icons] | [2 shape icons: rect/brush] | [3 strength/shade dots]
// For other tools: [3 size dots] | [6 color dots]
- (BOOL)hitSubBar:(CGPoint)local
         styleOut:(NSInteger *)styleOut
         brushOut:(NSInteger *)brushOut
          sizeOut:(NSInteger *)sizeOut
         colorOut:(NSInteger *)colorOut
           tipOut:(NSString *__autoreleasing *)tipOut
          rectOut:(CGRect *)rectOut {
    if (styleOut) *styleOut = -1;
    if (brushOut) *brushOut = -1;
    if (sizeOut) *sizeOut = -1;
    if (colorOut) *colorOut = -1;
    if (tipOut) *tipOut = nil;
    if (rectOut) *rectOut = CGRectZero;
    if (CGRectIsEmpty(self.subBar) || !contains(self.subBar, local))
        return NO;

    SNCaptureSession *s = self.capture;
    BOOL en = s.english;
    if (s.activeTool == SNToolMosaic) {
        CGFloat x = self.subBar.origin.x + 6;
        NSArray *styleTips = en ? @[ @"Mosaic", @"Frosted blur", @"Solid mask" ]
                                : @[ @"马赛克", @"毛玻璃模糊", @"纯色遮盖" ];
        for (NSInteger i = 0; i < 3; i++) {
            CGRect cell = CGRectMake(x + i * 26, self.subBar.origin.y + 3, 24, kSubH - 6);
            if (contains(cell, local)) {
                if (styleOut) *styleOut = i;
                if (tipOut) *tipOut = styleTips[i];
                if (rectOut) *rectOut = cell;
                return YES;
            }
        }
        CGFloat sx = x + 3 * 26 + 9;
        NSArray *shapeTips = en ? @[ @"Box redact", @"Brush redact" ]
                                : @[ @"框选打码", @"涂抹打码" ];
        for (NSInteger i = 0; i < 2; i++) {
            CGRect cell = CGRectMake(sx + i * 26, self.subBar.origin.y + 3, 24, kSubH - 6);
            if (contains(cell, local)) {
                if (brushOut) *brushOut = i;
                if (tipOut) *tipOut = shapeTips[i];
                if (rectOut) *rectOut = cell;
                return YES;
            }
        }
        CGFloat dx = sx + 2 * 26 + 9;
        if (s.mosaicStyle == SNRedactSolid) {
            for (NSInteger i = 0; i < 3; i++) {
                CGRect cell = CGRectMake(dx + i * 22, self.subBar.origin.y, 22, kSubH);
                if (contains(cell, local)) {
                    if (sizeOut) *sizeOut = i;
                    if (rectOut) *rectOut = cell;
                    return YES;
                }
            }
        } else if (!CGRectIsEmpty(self.sliderRect) && contains(NSInsetRect(self.sliderRect, -6, -6), local)) {
            if (tipOut) {
                *tipOut = [NSString stringWithFormat:@"%ld%%", (long)lround(s.redactStrength * 100.0)];
            }
            if (rectOut) *rectOut = self.sliderRect;
            return YES;
        }
        return NO;
    }

    CGFloat x = self.subBar.origin.x + 8;
    for (NSInteger i = 0; i < 3; i++) {
        CGRect cell = CGRectMake(x + i * 22, self.subBar.origin.y, 22, kSubH);
        if (contains(cell, local)) {
            if (sizeOut) *sizeOut = i;
            if (rectOut) *rectOut = cell;
            return YES;
        }
    }
    CGFloat cx = x + 3 * 22 + 9;
    for (NSInteger i = 0; i < 6; i++) {
        CGRect cell = CGRectMake(cx + i * 22, self.subBar.origin.y, 22, kSubH);
        if (contains(cell, local)) {
            if (colorOut) *colorOut = i;
            if (rectOut) *rectOut = cell;
            return YES;
        }
    }
    return NO;
}
- (int)hitHandle:(CGPoint)p rect:(CGRect)r {
    for (int i = 0; i < 9; i++) {
        if (i == 4)
            continue;
        CGPoint h = handle(r, i);
        if (fabs(p.x - h.x) <= 8 && fabs(p.y - h.y) <= 8)
            return i;
    }
    return -1;
}
- (void)updateCursorForLocal:(CGPoint)local global:(CGPoint)p {
    SNCaptureSession *s = self.capture;
    if (self.down) {
        if (self.drag == 4)
            [NSCursor.closedHandCursor set];
        else
            [NSCursor.crosshairCursor set];
        return;
    }
    if (s.locked) {
        if ([self hitAction:local] >= 0 ||
            [self hitSubBar:local styleOut:NULL brushOut:NULL sizeOut:NULL colorOut:NULL tipOut:NULL
                    rectOut:NULL]) {
            [NSCursor.pointingHandCursor set];
            return;
        }
        int h = [self hitHandle:p rect:s.selection];
        if (h == 1 || h == 7) {
            [NSCursor.resizeUpDownCursor set];
            return;
        }
        if (h == 3 || h == 5) {
            [NSCursor.resizeLeftRightCursor set];
            return;
        }
        if (h >= 0) {
            [NSCursor.crosshairCursor set];
            return;
        }
        if (contains(s.selection, p)) {
            if (s.activeTool == SNToolText)
                [NSCursor.IBeamCursor set];
            else if (s.activeTool != SNToolNone)
                [NSCursor.crosshairCursor set];
            else
                [NSCursor.openHandCursor set];
            return;
        }
    }
    [NSCursor.crosshairCursor set];
}
- (void)commitTextEditor {
    if (!_textEditor)
        return;
    NSString *trimmed =
        [_textEditor.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    [_textEditor removeFromSuperview];
    _textEditor = nil;
    if (trimmed.length) {
        SNAnnotation *ann = [SNAnnotation new];
        ann.kind = SNToolText;
        ann.sizeIndex = self.capture.activeSize;
        ann.colorIndex = self.capture.activeColor;
        ann.start = _textAnchor;
        ann.text = trimmed;
        [self.capture.annotations addObject:ann];
    }
    [self.window makeFirstResponder:self];
    [self refresh];
}
- (void)cancelTextEditor {
    if (!_textEditor)
        return;
    [_textEditor removeFromSuperview];
    _textEditor = nil;
    [self.window makeFirstResponder:self];
    [self refresh];
}
- (void)startTextAtGlobal:(CGPoint)p {
    [self commitTextEditor];
    CGPoint local = CGPointMake(p.x - _screen.origin.x, p.y - _screen.origin.y);
    CGRect selLocal = CGRectOffset(self.capture.selection, -_screen.origin.x, -_screen.origin.y);
    CGFloat fontSize = fontSizeFor(self.capture.activeSize);
    CGFloat fieldH = ceil(fontSize * 1.45) + 6;
    CGFloat maxW = MAX(100, CGRectGetMaxX(selLocal) - local.x - 4);
    CGFloat x = clamp(local.x, CGRectGetMinX(selLocal) + 4,
                      MAX(CGRectGetMinX(selLocal) + 4, CGRectGetMaxX(selLocal) - 100));
    CGFloat y = clamp(local.y - fieldH / 2, CGRectGetMinY(selLocal) + 4,
                      MAX(CGRectGetMinY(selLocal) + 4, CGRectGetMaxY(selLocal) - fieldH));
    _textAnchor = CGPointMake(x + _screen.origin.x, y + _screen.origin.y);
    NSTextField *tf = [[NSTextField alloc] initWithFrame:NSMakeRect(x, y, MIN(280, maxW), fieldH)];
    tf.font = [NSFont systemFontOfSize:fontSize weight:NSFontWeightSemibold];
    tf.textColor = paletteColor(self.capture.activeColor);
    tf.drawsBackground = YES;
    tf.backgroundColor = [NSColor colorWithWhite:0.08 alpha:0.65];
    tf.bordered = YES;
    tf.focusRingType = NSFocusRingTypeNone;
    tf.delegate = self;
    [self addSubview:tf];
    _textEditor = tf;
    [self.window makeFirstResponder:tf];
}
- (BOOL)control:(NSControl *)control textView:(NSTextView *)textView doCommandBySelector:(SEL)cmd {
    (void)control;
    (void)textView;
    if (cmd == @selector(insertNewline:)) {
        [self commitTextEditor];
        return YES;
    }
    if (cmd == @selector(cancelOperation:)) {
        [self cancelTextEditor];
        return YES;
    }
    return NO;
}
- (void)selectTool:(SNTool)tool {
    [self commitTextEditor];
    self.capture.activeTool = (self.capture.activeTool == tool) ? SNToolNone : tool;
    [self refresh];
}
- (void)undoAnnotation {
    if (_textEditor) {
        [self cancelTextEditor];
        return;
    }
    if (self.capture.annotations.count) {
        [self.capture.annotations removeLastObject];
        [self refresh];
    }
}
- (void)hover:(NSEvent *)e {
    SNCaptureSession *s = self.capture;
    if (!s.active || self.down)
        return;
    CGPoint p = [self point:e];
    CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];
    s.cursor = p;
    if (!contains(self.screen, p))
        return;
    if (!self.window.keyWindow)
        [self.window makeKeyWindow];
    _hoveredAction = [self hitAction:local];
    NSString *subTip = nil;
    CGRect subRect = CGRectZero;
    [self hitSubBar:local styleOut:NULL brushOut:NULL sizeOut:NULL colorOut:NULL tipOut:&subTip
            rectOut:&subRect];
    _hoveredSubTip = subTip;
    _hoveredSubRect = subRect;
    [self updateCursorForLocal:local global:p];
    NSUInteger revision = ++s.revision;
    if (s.locked) {
        [self refresh];
        return;
    }
    self.parents = nil;
    self.depth = 0;
    s.source = nil;
    s.selection = CGRectZero;
    if (e.modifierFlags & NSEventModifierFlagControl) {
        [self refresh];
        return;
    }
    CGRect limit = self.screen;
    pid_t pid = 0;
    for (NSDictionary *w in s.windows) {
        CGRect r = SNBounds(w[@"rect"]);
        if (contains(r, p)) {
            limit = r;
            pid = [w[@"pid"] intValue];
            s.source = SNValue(w[@"source_app"]);
            break;
        }
    }
    s.selection = limit;
    [self refresh];
    BOOL ax = s.ax && pid;
    uint64_t ctx = s.ctx;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 25 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
      if (!s.active || s.revision != revision)
          return;
      dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSArray *chain = ax ? controls(pid, p, limit) : nil;
        CGRect best = chain.count ? [chain.firstObject rectValue] : sn_edge(ctx, p, limit);
        dispatch_async(dispatch_get_main_queue(), ^{
          if (!s.active || s.revision != revision || CGRectIsEmpty(best))
              return;
          self.parents = chain;
          s.selection = best;
          [self refresh];
        });
      });
    });
}
- (void)mouseMoved:(NSEvent *)e {
    [self hover:e];
}
- (void)flagsChanged:(NSEvent *)e {
    [self hover:e];
}
- (void)cycleDepth:(NSInteger)delta {
    if (self.capture.locked || !self.parents.count)
        return;
    NSInteger count = (NSInteger)self.parents.count;
    self.depth = (self.depth + delta + count) % count;
    self.capture.selection = self.parents[self.depth].rectValue;
    [self refresh];
}
- (void)scrollWheel:(NSEvent *)e {
    if (!e.scrollingDeltaY)
        return;
    SNCaptureSession *s = self.capture;
    if (s.locked && s.activeTool == SNToolMosaic && s.mosaicStyle != SNRedactSolid) {
        CGFloat step = e.hasPreciseScrollingDeltas ? (e.scrollingDeltaY * 0.005)
                                                   : (e.scrollingDeltaY > 0 ? 0.05 : -0.05);
        s.redactStrength = clamp(s.redactStrength + step, 0.20, 1.00);
        _hoveredSubTip = [NSString stringWithFormat:@"%ld%%", (long)lround(s.redactStrength * 100.0)];
        _hoveredSubRect = self.sliderRect;
        [self refresh];
        return;
    }
    if (s.locked || !self.parents.count)
        return;
    [self cycleDepth:e.scrollingDeltaY < 0 ? 1 : -1];
}
- (void)cancel {
    [self cancelTextEditor];
    [self.capture finish:@{@"kind" : @"cancel"}];
}
- (void)rightMouseDown:(NSEvent *)e {
    (void)e;
    if (_textEditor) {
        [self cancelTextEditor];
        return;
    }
    if (self.capture.activeTool != SNToolNone) {
        self.capture.activeTool = SNToolNone;
        [self refresh];
        return;
    }
    [self cancel];
}

- (void)mouseDown:(NSEvent *)e {
    SNCaptureSession *s = self.capture;
    ++s.revision;
    CGPoint p = [self point:e];
    s.cursor = p;
    self.initial = s.selection;
    CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];

    if (!CGRectIsEmpty(self.sliderRect) && s.activeTool == SNToolMosaic &&
        s.mosaicStyle != SNRedactSolid && contains(NSInsetRect(self.sliderRect, -6, -6), local)) {
        CGFloat t = clamp((local.x - CGRectGetMinX(self.sliderRect)) / MAX(1.0, self.sliderRect.size.width),
                          0.0, 1.0);
        s.redactStrength = 0.20 + t * 0.80;
        self.down = YES;
        self.draggingSlider = YES;
        _hoveredSubTip = [NSString stringWithFormat:@"%ld%%", (long)lround(s.redactStrength * 100.0)];
        _hoveredSubRect = self.sliderRect;
        [self refresh];
        return;
    }

    NSInteger subStyle = -1, subBrush = -1, subSize = -1, subColor = -1;
    if ([self hitSubBar:local styleOut:&subStyle brushOut:&subBrush sizeOut:&subSize colorOut:&subColor
                 tipOut:NULL rectOut:NULL]) {
        if (subStyle >= 0)
            s.mosaicStyle = subStyle;
        if (subBrush >= 0)
            s.mosaicBrush = (subBrush == 1);
        if (subSize >= 0)
            s.activeSize = subSize;
        if (subColor >= 0)
            s.activeColor = subColor;
        if (_textEditor) {
            _textEditor.font = [NSFont systemFontOfSize:fontSizeFor(s.activeSize)
                                                 weight:NSFontWeightSemibold];
            _textEditor.textColor = paletteColor(s.activeColor);
        }
        [self refresh];
        return;
    }

    NSInteger action = [self hitAction:local];
    if (action >= 0) {
        if (action <= 4) {
            [self selectTool:(SNTool)(action + 1)];
        } else if (action == 5) {
            [self undoAnnotation];
        } else if (action == 10) {
            [self cancel];
        } else {
            [s commit:@[ @"copy", @"pin", @"save", @"ocr" ][action - 6]];
        }
        return;
    }

    if (_textEditor) {
        [self commitTextEditor];
        if (s.activeTool == SNToolText && contains(s.selection, p)) {
            [self startTextAtGlobal:p];
            return;
        }
    }

    if (s.locked && s.activeTool != SNToolNone && contains(s.selection, p) &&
        [self hitHandle:p rect:s.selection] < 0) {
        if (s.activeTool == SNToolText) {
            [self startTextAtGlobal:p];
            return;
        }
        SNAnnotation *ann = [SNAnnotation new];
        ann.kind = (SNTool)s.activeTool;
        ann.redactStyle = (SNRedactStyle)s.mosaicStyle;
        ann.redactStrength = s.redactStrength;
        ann.sizeIndex = s.activeSize;
        ann.colorIndex = s.activeColor;
        ann.start = p;
        ann.end = p;
        // Default to box redaction; Shift temporarily toggles between box and brush.
        BOOL shift = (e.modifierFlags & NSEventModifierFlagShift) != 0;
        BOOL useBrush = s.mosaicBrush ? !shift : shift;
        ann.mosaicRect = (ann.kind == SNToolMosaic && !useBrush);
        if (ann.kind == SNToolPen || (ann.kind == SNToolMosaic && !ann.mosaicRect)) {
            ann.points = [NSMutableArray arrayWithObject:[NSValue valueWithPoint:p]];
        }
        _draft = ann;
        self.down = YES;
        self.drag = -2;
        [self refresh];
        return;
    }

    if (e.clickCount == 2 && s.activeTool == SNToolNone && contains(s.selection, p)) {
        [s commit:@"copy"];
        return;
    }
    if (e.modifierFlags & NSEventModifierFlagControl) {
        s.locked = NO;
        s.activeTool = SNToolNone;
        [s.annotations removeAllObjects];
        s.selection = CGRectZero;
        s.source = nil;
    }
    self.start = p;
    self.down = YES;
    self.drag = -1;
    _hoveredAction = -1;
    _hoveredSubTip = nil;
    _latchX = _latchY = NAN;
    if (s.locked) {
        int h = [self hitHandle:p rect:self.initial];
        if (h >= 0) {
            self.drag = h;
            [self updateCursorForLocal:local global:p];
            return;
        }
        if (contains(self.initial, p)) {
            self.drag = 4;
            [self updateCursorForLocal:local global:p];
            return;
        }
    }
    [self updateCursorForLocal:local global:p];
}
- (CGRect)clampedRect:(CGRect)r {
    if (r.size.width <= _screen.size.width) {
        r.origin.x = clamp(r.origin.x, NSMinX(_screen), NSMaxX(_screen) - r.size.width);
    }
    if (r.size.height <= _screen.size.height) {
        r.origin.y = clamp(r.origin.y, NSMinY(_screen), NSMaxY(_screen) - r.size.height);
    }
    return r;
}
- (void)mouseDragged:(NSEvent *)e {
    if (!self.down)
        return;
    SNCaptureSession *s = self.capture;
    if (self.draggingSlider) {
        CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];
        CGFloat t = clamp((local.x - CGRectGetMinX(self.sliderRect)) / MAX(1.0, self.sliderRect.size.width),
                          0.0, 1.0);
        s.redactStrength = 0.20 + t * 0.80;
        _hoveredSubTip = [NSString stringWithFormat:@"%ld%%", (long)lround(s.redactStrength * 100.0)];
        _hoveredSubRect = self.sliderRect;
        [self refresh];
        return;
    }
    CGPoint p = [self point:e];
    s.cursor = p;
    if (self.drag == -2 && _draft) {
        CGPoint clamped = CGPointMake(clamp(p.x, CGRectGetMinX(s.selection), CGRectGetMaxX(s.selection)),
                                      clamp(p.y, CGRectGetMinY(s.selection), CGRectGetMaxY(s.selection)));
        _draft.end = clamped;
        _draft.cachedFrosted = nil;
        if (_draft.points) {
            CGPoint prev = _draft.points.lastObject.pointValue;
            if (hypot(clamped.x - prev.x, clamped.y - prev.y) >= 2.0)
                [_draft.points addObject:[NSValue valueWithPoint:clamped]];
        }
        [self refresh];
        return;
    }
    CGRect r = self.initial;
    if (self.drag == 4) {
        s.selection = [self clampedRect:CGRectOffset(r, p.x - self.start.x, p.y - self.start.y)];
    } else {
        CGPoint a = self.drag < 0 ? self.start : handle(r, 8 - self.drag);
        if (!(e.modifierFlags & NSEventModifierFlagControl)) {
            NSMutableData *xs = [NSMutableData data], *ys = [NSMutableData data];
            for (NSDictionary *w in [s.windows arrayByAddingObject:@{@"rect" : SNRect(r)}]) {
                CGRect b = SNBounds(w[@"rect"]);
                double x[] = {NSMinX(b), NSMaxX(b)}, y[] = {NSMinY(b), NSMaxY(b)};
                [xs appendBytes:x length:sizeof(x)];
                [ys appendBytes:y length:sizeof(y)];
            }
            p.x = sn_snap(p.x, xs.bytes, xs.length / sizeof(double), &_latchX);
            p.y = sn_snap(p.y, ys.bytes, ys.length / sizeof(double), &_latchY);
        } else {
            _latchX = _latchY = NAN;
        }
        if (self.drag >= 0 && self.drag % 3 == 1) {
            a.x = NSMinX(r);
            p.x = NSMaxX(r);
        }
        if (self.drag >= 0 && self.drag / 3 == 1) {
            a.y = NSMinY(r);
            p.y = NSMaxY(r);
        }
        s.selection = CGRectStandardize(CGRectMake(a.x, a.y, p.x - a.x, p.y - a.y));
    }
    s.locked = YES;
    [self refresh];
}
- (void)mouseUp:(NSEvent *)e {
    if (!self.down)
        return;
    self.down = NO;
    if (self.draggingSlider) {
        self.draggingSlider = NO;
        [self refresh];
        return;
    }
    if (self.drag == -2 && _draft) {
        BOOL valid = _draft.points ? _draft.points.count > 0
                                   : hypot(_draft.end.x - _draft.start.x, _draft.end.y - _draft.start.y) >= 3.0;
        if (valid)
            [self.capture.annotations addObject:_draft];
        _draft = nil;
        self.drag = -1;
        [self refresh];
        return;
    }
    self.capture.locked = !CGRectIsEmpty(self.capture.selection);
    CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];
    _hoveredAction = [self hitAction:local];
    [self updateCursorForLocal:local global:[self point:e]];
    [self refresh];
}
- (NSArray *)colors {
    CGPoint p = self.capture.cursor;
    NSInteger x =
        clamp(floor((p.x - _screen.origin.x) * _pixels.width / _screen.size.width), 0, _pixels.width - 1);
    NSInteger y =
        clamp(floor((p.y - _screen.origin.y) * _pixels.height / _screen.size.height), 0, _pixels.height - 1);
    const uint8_t *b = (const uint8_t *)_data.bytes + 4 * (y * (NSInteger)_pixels.width + x);
    return @[
        [NSString stringWithFormat:@"#%02X%02X%02X", b[2], b[1], b[0]],
        [NSString stringWithFormat:@"rgb(%u, %u, %u)", b[2], b[1], b[0]],
        [NSColor colorWithSRGBRed:b[2] / 255.0 green:b[1] / 255.0 blue:b[0] / 255.0 alpha:1.0]
    ];
}
- (void)keyDown:(NSEvent *)e {
    SNCaptureSession *s = self.capture;
    NSString *k = e.charactersIgnoringModifiers.lowercaseString;
    BOOL cmd = (e.modifierFlags & NSEventModifierFlagCommand) != 0;
    BOOL shift = (e.modifierFlags & NSEventModifierFlagShift) != 0;
    if (e.keyCode == 53) {
        if (_textEditor) {
            [self cancelTextEditor];
        } else if (s.activeTool != SNToolNone) {
            s.activeTool = SNToolNone;
            [self refresh];
        } else {
            [self cancel];
        }
    } else if (cmd && [k isEqual:@"z"]) {
        [self undoAnnotation];
    } else if (cmd && [k isEqual:@"s"]) {
        [s commit:@"save"];
    } else if (e.keyCode == 36 || e.keyCode == 76) {
        [s commit:@"copy"];
    } else if (e.keyCode == 99) {
        [s commit:@"pin"];
    } else if (e.keyCode == 48) {
        [self cycleDepth:shift ? -1 : 1];
    } else if (s.locked && !cmd && [k isEqual:@"1"]) {
        [self selectTool:SNToolRect];
    } else if (s.locked && !cmd && [k isEqual:@"2"]) {
        [self selectTool:SNToolArrow];
    } else if (s.locked && !cmd && [k isEqual:@"3"]) {
        [self selectTool:SNToolPen];
    } else if (s.locked && !cmd && [k isEqual:@"4"]) {
        [self selectTool:SNToolMosaic];
    } else if (s.locked && !cmd && [k isEqual:@"5"]) {
        [self selectTool:SNToolText];
    } else if ([k isEqual:@"c"]) {
        for (NSPanel *panel in s.panels.copy) {
            SNOverlay *v = (SNOverlay *)panel.contentView;
            if (!contains(v.screen, s.cursor))
                continue;
            NSArray *colors = v.colors;
            NSPasteboard *pb = NSPasteboard.generalPasteboard;
            [pb clearContents];
            if ([pb setString:colors[shift ? 1 : 0] forType:NSPasteboardTypeString])
                [s finish:@{@"kind" : @"color", @"hex" : colors[0], @"rgb" : colors[1]}];
            break;
        }
    } else if (e.keyCode >= 123 && e.keyCode <= 126 && !CGRectIsEmpty(s.selection)) {
        ++s.revision;
        s.locked = YES;
        double dx = ((e.keyCode == 124) - (e.keyCode == 123)) * _screen.size.width / _pixels.width;
        double dy = ((e.keyCode == 125) - (e.keyCode == 126)) * _screen.size.height / _pixels.height;
        CGRect r = s.selection;
        if (shift) {
            r.size.width = MAX(_screen.size.width / _pixels.width, r.size.width + dx);
            r.size.height = MAX(_screen.size.height / _pixels.height, r.size.height + dy);
        } else {
            r = [self clampedRect:CGRectOffset(r, dx, dy)];
        }
        if (!CGRectIsEmpty(r))
            s.selection = r;
        [self refresh];
    }
}
- (BOOL)performKeyEquivalent:(NSEvent *)e {
    if (e.modifierFlags & NSEventModifierFlagCommand) {
        NSString *k = e.charactersIgnoringModifiers.lowercaseString;
        if ([k isEqual:@"s"] || ([k isEqual:@"z"] && !_textEditor)) {
            [self keyDown:e];
            return YES;
        }
    }
    return [super performKeyEquivalent:e];
}
- (NSString *)tooltipForAction:(NSInteger)index {
    SNCaptureSession *s = self.capture;
    NSString *pinKey = s.pinShortcut.length ? s.pinShortcut : @"F3";
    if (s.english) {
        NSArray *tips = @[
            @"Rect 1", @"Arrow 2", @"Pen 3", @"Redact 4", @"Text 5", @"Undo ⌘Z",
            @"Copy ↵", [NSString stringWithFormat:@"Pin %@", pinKey], @"Save ⌘S", @"OCR", @"Cancel Esc"
        ];
        return index >= 0 && index < kBarCount ? tips[index] : nil;
    }
    NSArray *tips = @[
        @"矩形 1", @"箭头 2", @"画笔 3", @"打码 4", @"文字 5", @"撤销 ⌘Z",
        @"复制 ↵", [NSString stringWithFormat:@"贴图 %@", pinKey], @"保存 ⌘S", @"识字", @"取消 Esc"
    ];
    return index >= 0 && index < kBarCount ? tips[index] : nil;
}

- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    SNCaptureSession *s = self.capture;
    CGRect r = CGRectOffset(s.selection, -_screen.origin.x, -_screen.origin.y);
    [_image drawInRect:self.bounds
              fromRect:NSZeroRect
             operation:NSCompositingOperationCopy
              fraction:1
        respectFlipped:YES
                 hints:nil];

    // Draw committed and in-progress annotations clipped cleanly to the selection.
    if (!CGRectIsEmpty(r) && (s.annotations.count || _draft)) {
        [NSGraphicsContext saveGraphicsState];
        NSRectClip(r);
        for (SNAnnotation *ann in s.annotations)
            drawAnnotation(ann, s, _screen.origin);
        if (_draft) {
            drawAnnotation(_draft, s, _screen.origin);
            // Crisp hairline preview frame while dragging a box redaction.
            if (_draft.kind == SNToolMosaic && _draft.mosaicRect) {
                CGRect dr = CGRectStandardize(
                    CGRectMake(_draft.start.x - _screen.origin.x, _draft.start.y - _screen.origin.y,
                               _draft.end.x - _draft.start.x, _draft.end.y - _draft.start.y));
                [[NSColor colorWithWhite:1.0 alpha:0.85] setStroke];
                NSBezierPath *guide = [NSBezierPath bezierPathWithRect:dr];
                guide.lineWidth = 1.0;
                [guide stroke];
            }
        }
        [NSGraphicsContext restoreGraphicsState];
    }

    NSBezierPath *mask = [NSBezierPath bezierPathWithRect:self.bounds];
    [mask appendBezierPathWithRect:r];
    mask.windingRule = NSWindingRuleEvenOdd;
    [[NSColor colorWithWhite:0 alpha:.40] setFill];
    [mask fill];
    self.bar = CGRectZero;
    self.subBar = CGRectZero;
    self.sliderRect = CGRectZero;

    if (!CGRectIsEmpty(r) && CGRectIntersectsRect(self.bounds, r)) {
        CGFloat line = MAX(1.0, 1.5 / self.window.backingScaleFactor);
        [NSColor.controlAccentColor setFill];
        NSFrameRectWithWidth(r, line);
        for (int i = 0; i < 9; i++) {
            if (i == 4)
                continue;
            CGPoint p = handle(r, i);
            CGRect hRect = NSMakeRect(round(p.x - 3.5), round(p.y - 3.5), 7, 7);
            NSBezierPath *dot = [NSBezierPath bezierPathWithRoundedRect:hRect xRadius:1.5 yRadius:1.5];
            [NSColor.whiteColor setFill];
            [dot fill];
            [NSColor.controlAccentColor setStroke];
            dot.lineWidth = 1;
            [dot stroke];
        }
        NSRect work = CGRectOffset(_work, -_screen.origin.x, -_screen.origin.y);
        NSString *title =
            [NSString stringWithFormat:@"%.0f × %.0f%@", r.size.width * _pixels.width / _screen.size.width,
                                       r.size.height * _pixels.height / _screen.size.height,
                                       s.source ? [@" · " stringByAppendingString:s.source] : @""];
        NSDictionary *dimAttrs = pillAttrs(YES, 11.5, NSColor.whiteColor);
        CGFloat pillW = clamp(ceil([title sizeWithAttributes:dimAttrs].width) + 20, 88, 280);
        CGRect pill = CGRectMake(clamp(NSMinX(r), NSMinX(work), NSMaxX(work) - pillW),
                                 clamp(NSMinY(r) - 30, NSMinY(work), NSMaxY(work) - 24), pillW, 24);
        plate(pill, 6);
        drawText(title, pill, dimAttrs);

        if (s.locked && (!self.down || self.draggingSlider)) {
            CGFloat extraH = s.activeTool != SNToolNone ? (kSubH + 6) : 0;
            CGFloat y = NSMaxY(r) + 10;
            BOOL placedBelow = YES;
            if (y + kBarH + extraH > NSMaxY(work)) {
                y = NSMinY(r) - kBarH - 10;
                placedBelow = NO;
            }
            self.bar = CGRectMake(clamp(NSMaxX(r) - kBarW, NSMinX(work), NSMaxX(work) - kBarW),
                                  clamp(y, NSMinY(work), NSMaxY(work) - kBarH), kBarW, kBarH);
            plate(self.bar, 8);

            // Hairline dividers between annotations, actions, and cancel.
            [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
            CGFloat sep1 = self.bar.origin.x + kBarPad + kBarCell * 6 + kBarGap / 2;
            CGFloat sep2 = self.bar.origin.x + kBarPad + kBarCell * 10 + kBarGap + kBarGap / 2;
            NSRectFill(NSMakeRect(round(sep1), self.bar.origin.y + 8, 1, kBarH - 16));
            NSRectFill(NSMakeRect(round(sep2), self.bar.origin.y + 8, 1, kBarH - 16));

            NSArray<NSString *> *symbols = @[
                @"rectangle",
                @"arrow.up.right",
                @"pencil.tip",
                @"checkerboard.rectangle",
                @"textformat",
                @"arrow.uturn.backward",
                @"doc.on.doc",
                @"pin",
                @"square.and.arrow.down",
                @"text.viewfinder",
                @"xmark",
            ];
            for (NSInteger i = 0; i < kBarCount; i++) {
                CGRect btn = [self barButtonRect:i];
                BOOL activeTool = (i <= 4 && s.activeTool == i + 1);
                BOOL disabled = (i == 5 && s.annotations.count == 0 && !_textEditor);
                if (activeTool) {
                    [NSColor.controlAccentColor setFill];
                    [[NSBezierPath bezierPathWithRoundedRect:btn xRadius:5 yRadius:5] fill];
                } else if (_hoveredAction == i && !disabled) {
                    NSColor *hi = i == 10 ? [NSColor colorWithSRGBRed:0.86 green:0.26 blue:0.26 alpha:0.32]
                                          : [NSColor colorWithWhite:1.0 alpha:0.15];
                    [hi setFill];
                    [[NSBezierPath bezierPathWithRoundedRect:btn xRadius:5 yRadius:5] fill];
                }
                NSColor *tint = disabled ? [NSColor colorWithWhite:1.0 alpha:0.32]
                                         : (i == 10 && _hoveredAction == i
                                                ? [NSColor colorWithSRGBRed:1.0 green:0.60 blue:0.60 alpha:1.0]
                                                : NSColor.whiteColor);
                drawSymbolTinted(symbols[i], btn, 13.0, tint);
            }

            if (s.activeTool != SNToolNone) {
                CGFloat subY = placedBelow ? NSMaxY(self.bar) + 6 : NSMinY(self.bar) - kSubH - 6;
                subY = clamp(subY, NSMinY(work), NSMaxY(work) - kSubH);

                if (s.activeTool == SNToolMosaic) {
                    CGFloat rightW = (s.mosaicStyle == SNRedactSolid) ? (3 * 22 + 4) : 112;
                    CGFloat subW = 12 + 3 * 26 + 9 + 2 * 26 + 9 + rightW;
                    CGFloat subX = clamp(NSMinX(self.bar), NSMinX(work), NSMaxX(work) - subW);
                    self.subBar = CGRectMake(subX, subY, subW, kSubH);
                    plate(self.subBar, 7);

                    // 3 redaction styles: Mosaic / Frosted blur / Solid mask
                    CGFloat x = subX + 6;
                    NSArray<NSString *> *styleIcons = @[
                        @"checkerboard.rectangle", @"aqi.medium", @"rectangle.fill"
                    ];
                    for (NSInteger i = 0; i < 3; i++) {
                        CGRect cell = CGRectMake(x + i * 26, subY + 3, 24, kSubH - 6);
                        if (s.mosaicStyle == i) {
                            [NSColor.controlAccentColor setFill];
                            [[NSBezierPath bezierPathWithRoundedRect:cell xRadius:5 yRadius:5] fill];
                        }
                        drawSymbolTinted(styleIcons[i], cell, 12.0, NSColor.whiteColor);
                    }
                    // Divider
                    [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
                    NSRectFill(NSMakeRect(round(x + 3 * 26 + 4), subY + 6, 1, kSubH - 12));

                    // 2 shapes: Box (default) / Brush
                    CGFloat sx = x + 3 * 26 + 9;
                    NSArray<NSString *> *shapeIcons = @[ @"rectangle.dashed", @"paintbrush.pointed" ];
                    for (NSInteger i = 0; i < 2; i++) {
                        CGRect cell = CGRectMake(sx + i * 26, subY + 3, 24, kSubH - 6);
                        BOOL selected = (i == 0 && !s.mosaicBrush) || (i == 1 && s.mosaicBrush);
                        if (selected) {
                            [[NSColor colorWithWhite:1.0 alpha:0.22] setFill];
                            [[NSBezierPath bezierPathWithRoundedRect:cell xRadius:5 yRadius:5] fill];
                        }
                        drawSymbolTinted(shapeIcons[i], cell, 12.0, NSColor.whiteColor);
                    }
                    // Divider
                    [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
                    NSRectFill(NSMakeRect(round(sx + 2 * 26 + 4), subY + 6, 1, kSubH - 12));

                    CGFloat dx = sx + 2 * 26 + 9;
                    if (s.mosaicStyle == SNRedactSolid) {
                        for (NSInteger i = 0; i < 3; i++) {
                            CGFloat cx = dx + i * 22 + 11;
                            CGFloat cy = subY + kSubH / 2;
                            if (s.activeSize == i) {
                                [NSColor.whiteColor setStroke];
                                NSBezierPath *ring =
                                    [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx - 8, cy - 8, 16, 16)];
                                ring.lineWidth = 1.5;
                                [ring stroke];
                            }
                            [solidRedactColor(i) setFill];
                            NSBezierPath *dot =
                                [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx - 5.5, cy - 5.5, 11, 11)];
                            [dot fill];
                            [[NSColor colorWithWhite:1.0 alpha:0.35] setStroke];
                            dot.lineWidth = 1;
                            [dot stroke];
                        }
                    } else {
                        // Continuous blur/mosaic strength slider [20%..100%] + numeric readout.
                        CGFloat trackW = 64.0;
                        CGFloat cy = subY + kSubH / 2.0;
                        self.sliderRect = CGRectMake(dx + 4, cy - 6, trackW, 12);
                        CGRect track = CGRectMake(dx + 4, cy - 1.5, trackW, 3);
                        [[NSColor colorWithWhite:1.0 alpha:0.22] setFill];
                        [[NSBezierPath bezierPathWithRoundedRect:track xRadius:1.5 yRadius:1.5] fill];
                        CGFloat norm = clamp((s.redactStrength - 0.20) / 0.80, 0.0, 1.0);
                        CGRect fill = CGRectMake(dx + 4, cy - 1.5, trackW * norm, 3);
                        [NSColor.controlAccentColor setFill];
                        [[NSBezierPath bezierPathWithRoundedRect:fill xRadius:1.5 yRadius:1.5] fill];
                        CGFloat kx = dx + 4 + trackW * norm;
                        [NSColor.whiteColor setFill];
                        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(kx - 5, cy - 5, 10, 10)] fill];
                        NSString *pct = [NSString stringWithFormat:@"%ld%%", (long)lround(s.redactStrength * 100.0)];
                        drawText(pct, CGRectMake(dx + 4 + trackW + 2, subY, 42, kSubH),
                                 pillAttrs(YES, 10.5, [NSColor colorWithWhite:1.0 alpha:0.82]));
                    }
                } else {
                    CGFloat subW = 16 + 3 * 22 + 9 + 6 * 22;
                    CGFloat subX = clamp(NSMinX(self.bar), NSMinX(work), NSMaxX(work) - subW);
                    self.subBar = CGRectMake(subX, subY, subW, kSubH);
                    plate(self.subBar, 7);

                    CGFloat x = subX + 8;
                    const CGFloat radii[3] = {3.0, 4.5, 6.2};
                    for (NSInteger i = 0; i < 3; i++) {
                        CGFloat cx = x + i * 22 + 11;
                        CGFloat cy = subY + kSubH / 2;
                        if (s.activeSize == i) {
                            [[NSColor colorWithWhite:1.0 alpha:0.20] setFill];
                            [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx - 9, cy - 9, 18, 18)] fill];
                        }
                        CGFloat rad = radii[i];
                        [NSColor.whiteColor setFill];
                        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx - rad, cy - rad, rad * 2, rad * 2)]
                            fill];
                    }
                    [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
                    NSRectFill(NSMakeRect(round(x + 3 * 22 + 4), subY + 6, 1, kSubH - 12));
                    CGFloat cx0 = x + 3 * 22 + 9;
                    for (NSInteger i = 0; i < 6; i++) {
                        CGFloat cx = cx0 + i * 22 + 11;
                        CGFloat cy = subY + kSubH / 2;
                        if (s.activeColor == i) {
                            [NSColor.whiteColor setStroke];
                            NSBezierPath *ring =
                                [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx - 8, cy - 8, 16, 16)];
                            ring.lineWidth = 1.5;
                            [ring stroke];
                        }
                        [paletteColor(i) setFill];
                        NSBezierPath *dot =
                            [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx - 5.5, cy - 5.5, 11, 11)];
                        [dot fill];
                        if (i == 5) {
                            [[NSColor colorWithWhite:1.0 alpha:0.35] setStroke];
                            dot.lineWidth = 1;
                            [dot stroke];
                        }
                    }
                }
            }

            NSString *tip = [self tooltipForAction:_hoveredAction];
            CGRect tipAnchor = _hoveredAction >= 0 ? [self barButtonRect:_hoveredAction] : CGRectZero;
            if (!tip.length && _hoveredSubTip.length) {
                tip = _hoveredSubTip;
                tipAnchor = _hoveredSubRect;
            }
            if (tip.length) {
                NSDictionary *tipAttrs = pillAttrs(NO, 11, NSColor.whiteColor);
                CGFloat tipW = ceil([tip sizeWithAttributes:tipAttrs].width) + 18;
                CGFloat tipX = clamp(NSMidX(tipAnchor) - tipW / 2, NSMinX(work), NSMaxX(work) - tipW);
                CGRect group = CGRectIsEmpty(self.subBar) ? self.bar : CGRectUnion(self.bar, self.subBar);
                CGFloat tipY = placedBelow ? (NSMinY(group) - 28) : (NSMaxY(group) + 6);
                if (tipY < NSMinY(work))
                    tipY = NSMaxY(group) + 6;
                if (tipY + 22 > NSMaxY(work))
                    tipY = NSMinY(group) - 28;
                CGRect tipRect = CGRectMake(tipX, clamp(tipY, NSMinY(work), NSMaxY(work) - 22), tipW, 22);
                plate(tipRect, 5);
                drawText(tip, tipRect, tipAttrs);
            }
        }
    }
    if (contains(_screen, s.cursor) && (!s.locked || (self.down && self.drag != -2 && !self.draggingSlider))) {
        CGFloat x = s.cursor.x - _screen.origin.x, y = s.cursor.y - _screen.origin.y;
        CGRect loupe = CGRectMake(x + 158 > NSWidth(self.bounds) ? x - 158 : x + 18,
                                  y + 144 > NSHeight(self.bounds) ? y - 144 : y + 18, 140, 126);
        plate(loupe, 8);
        [NSGraphicsContext saveGraphicsState];
        CGRect zoomBox = NSInsetRect(CGRectMake(loupe.origin.x, loupe.origin.y, 140, 96), 5, 5);
        [[NSBezierPath bezierPathWithRoundedRect:zoomBox xRadius:4 yRadius:4] addClip];
        CGFloat sx = _pixels.width / _screen.size.width, sy = _pixels.height / _screen.size.height;
        CGFloat cx = NSMidX(zoomBox), cy = NSMidY(zoomBox);
        NSGraphicsContext.currentContext.imageInterpolation = NSImageInterpolationNone;
        [_image drawInRect:CGRectMake(cx - (floor(x * sx) + .5) * 8, cy - (floor(y * sy) + .5) * 8,
                                      _pixels.width * 8, _pixels.height * 8)
                  fromRect:NSZeroRect
                 operation:NSCompositingOperationCopy
                  fraction:1
            respectFlipped:YES
                     hints:@{NSImageHintInterpolation : @(NSImageInterpolationNone)}];
        [[NSColor colorWithWhite:0 alpha:0.55] setFill];
        NSRectFill(NSMakeRect(cx - 1, NSMinY(zoomBox), 3, NSMidY(zoomBox) - NSMinY(zoomBox) - 4));
        NSRectFill(NSMakeRect(cx - 1, cy + 4, 3, NSMaxY(zoomBox) - cy - 4));
        NSRectFill(NSMakeRect(NSMinX(zoomBox), cy - 1, cx - NSMinX(zoomBox) - 4, 3));
        NSRectFill(NSMakeRect(cx + 4, cy - 1, NSMaxX(zoomBox) - cx - 4, 3));
        [NSColor.whiteColor setFill];
        NSRectFill(NSMakeRect(cx, NSMinY(zoomBox), 1, NSMidY(zoomBox) - NSMinY(zoomBox) - 4));
        NSRectFill(NSMakeRect(cx, cy + 4, 1, NSMaxY(zoomBox) - cy - 4));
        NSRectFill(NSMakeRect(NSMinX(zoomBox), cy, cx - NSMinX(zoomBox) - 4, 1));
        NSRectFill(NSMakeRect(cx + 4, cy, NSMaxX(zoomBox) - cx - 4, 1));
        [[NSColor colorWithWhite:0 alpha:0.75] setStroke];
        NSBezierPath *outerCell = [NSBezierPath bezierPathWithRect:NSMakeRect(cx - 5, cy - 5, 10, 10)];
        outerCell.lineWidth = 1;
        [outerCell stroke];
        [NSColor.whiteColor setStroke];
        NSBezierPath *innerCell = [NSBezierPath bezierPathWithRect:NSMakeRect(cx - 4, cy - 4, 8, 8)];
        innerCell.lineWidth = 1;
        [innerCell stroke];
        [NSGraphicsContext restoreGraphicsState];

        NSArray *colors = self.colors;
        CGRect swatch = NSMakeRect(loupe.origin.x + 10, loupe.origin.y + 103, 14, 14);
        NSBezierPath *swPath = [NSBezierPath bezierPathWithRoundedRect:swatch xRadius:3 yRadius:3];
        [(NSColor *)colors[2] setFill];
        [swPath fill];
        [[NSColor colorWithWhite:1 alpha:0.35] setStroke];
        swPath.lineWidth = 1;
        [swPath stroke];
        NSDictionary *hexAttrs = pillAttrs(YES, 11.5, NSColor.whiteColor);
        drawText(colors[0], NSMakeRect(loupe.origin.x + 26, loupe.origin.y + 98, 80, 24), hexAttrs);
        NSDictionary *keyAttrs = pillAttrs(YES, 10, [NSColor colorWithWhite:1 alpha:0.55]);
        drawText(@"C", NSMakeRect(loupe.origin.x + 108, loupe.origin.y + 98, 26, 24), keyAttrs);
    }
}
@end

void SNPrepareCommit(SNCaptureSession *self) {
    for (NSPanel *p in self.panels) {
        SNOverlay *v = (SNOverlay *)p.contentView;
        [v commitTextEditor];
    }
    if (!self.annotations.count || CGRectIsEmpty(self.selection))
        return;
    CGRect sel = self.selection;
    CGFloat maxScaleX = 1.0, maxScaleY = 1.0;
    for (NSPanel *p in self.panels) {
        SNOverlay *v = (SNOverlay *)p.contentView;
        if (CGRectIntersectsRect(v.screen, sel) && v.screen.size.width > 0 && v.screen.size.height > 0) {
            maxScaleX = MAX(maxScaleX, v.pixels.width / v.screen.size.width);
            maxScaleY = MAX(maxScaleY, v.pixels.height / v.screen.size.height);
        }
    }
    uint32_t outW = (uint32_t)MAX(1, lround(sel.size.width * maxScaleX));
    uint32_t outH = (uint32_t)MAX(1, lround(sel.size.height * maxScaleY));
    if ((uint64_t)outW * (uint64_t)outH > 134217728ULL)
        return;
    NSMutableData *buf = [NSMutableData dataWithLength:(size_t)outW * (size_t)outH * 4];
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef cg = CGBitmapContextCreate(buf.mutableBytes, outW, outH, 8, (size_t)outW * 4, space,
                                            kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
    CGColorSpaceRelease(space);
    if (!cg)
        return;

    CGContextTranslateCTM(cg, 0, outH);
    CGContextScaleCTM(cg, (CGFloat)outW / sel.size.width, -(CGFloat)outH / sel.size.height);

    NSGraphicsContext *prev = NSGraphicsContext.currentContext;
    NSGraphicsContext *ctx = [NSGraphicsContext graphicsContextWithCGContext:cg flipped:YES];
    NSGraphicsContext.currentContext = ctx;
    for (NSPanel *p in self.panels) {
        SNOverlay *v = (SNOverlay *)p.contentView;
        if (!CGRectIntersectsRect(v.screen, sel))
            continue;
        CGRect dst = CGRectOffset(v.screen, -sel.origin.x, -sel.origin.y);
        [v.image drawInRect:dst
                   fromRect:NSZeroRect
                  operation:NSCompositingOperationCopy
                   fraction:1
             respectFlipped:YES
                      hints:nil];
    }
    for (SNAnnotation *ann in self.annotations)
        drawAnnotation(ann, self, sel.origin);
    [ctx flushGraphics];
    NSGraphicsContext.currentContext = prev;
    CGContextRelease(cg);

    uint8_t *bytes = (uint8_t *)buf.mutableBytes;
    for (size_t i = 3; i < buf.length; i += 4)
        bytes[i] = 255;
    sn_annotated(self.ctx, bytes, outW, outH);
}

void SNPresent(SNCaptureSession *self, NSDictionary<NSNumber *, NSData *> *frames,
               NSDictionary<NSNumber *, NSValue *> *sizes) {
    SNOverlay *focus = nil;
    CGPoint cursor = SNFlip((CGRect){NSEvent.mouseLocation, CGSizeZero}).origin;
    for (NSScreen *screen in NSScreen.screens) {
        NSNumber *key = screen.deviceDescription[@"NSScreenNumber"];
        NSData *data = frames[key];
        if (!data)
            continue;
        CGSize size = sizes[key].sizeValue;
        SNKeyPanel *panel = [[SNKeyPanel alloc]
            initWithContentRect:screen.frame
                      styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                        backing:NSBackingStoreBuffered
                          defer:NO];
        panel.level = NSScreenSaverWindowLevel;
        panel.collectionBehavior =
            NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
        panel.acceptsMouseMovedEvents = YES;
        panel.hidesOnDeactivate = NO;
        panel.hasShadow = NO;
        panel.animationBehavior = NSWindowAnimationBehaviorNone;
        SNOverlay *view = [[SNOverlay alloc] initWithFrame:panel.contentView.bounds];
        [view addTrackingArea:[[NSTrackingArea alloc]
                                  initWithRect:NSZeroRect
                                       options:NSTrackingActiveAlways | NSTrackingMouseMoved |
                                               NSTrackingInVisibleRect
                                         owner:view
                                      userInfo:nil]];
        view.capture = self;
        view.screen = SNFlip(screen.frame);
        view.work = SNFlip(screen.visibleFrame);
        view.data = data;
        view.pixels = size;
        CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)data);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGImageRef cg = CGImageCreate(size.width, size.height, 8, 32, size.width * 4, space,
                                      kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst, provider, NULL,
                                      false, kCGRenderingIntentDefault);
        view.image = [[NSImage alloc] initWithCGImage:cg size:screen.frame.size];
        CGImageRelease(cg);
        CGColorSpaceRelease(space);
        CGDataProviderRelease(provider);
        panel.contentView = view;
        [panel makeFirstResponder:view];
        [self.panels addObject:panel];
        if (contains(view.screen, cursor))
            focus = view;
    }
    if (!focus || self.panels.count != frames.count) {
        [self finish:SNError(@"display_configuration_changed")];
        return;
    }
    self.cursor = cursor;
    self.selection = focus.screen;
    for (NSPanel *p in self.panels)
        [p orderFrontRegardless];
    [focus.window makeKeyAndOrderFront:nil];
    [focus hover:[NSEvent mouseEventWithType:NSEventTypeMouseMoved
                                    location:[focus.window convertPointFromScreen:NSEvent.mouseLocation]
                               modifierFlags:NSEvent.modifierFlags
                                   timestamp:0
                                windowNumber:focus.window.windowNumber
                                     context:nil
                                 eventNumber:0
                                  clickCount:0
                                    pressure:0]];
}
