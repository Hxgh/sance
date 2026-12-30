#import "SanceNative.h"
#import <CoreImage/CoreImage.h>
#import <unistd.h>
#import <QuartzCore/QuartzCore.h>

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
    NSArray *roles = @[ @"AXButton", @"AXTextField", @"AXTextArea", @"AXCheckBox", @"AXRadioButton",
                        @"AXPopUpButton", @"AXComboBox", @"AXSlider", @"AXLink", @"AXSwitch" ];
    for (int i = 0; i < 7 && node; i++) {
        AXUIElementRef item = (__bridge AXUIElementRef)node;
        AXUIElementSetMessagingTimeout(item, 0.04);
        NSString *role = attribute(item, kAXRoleAttribute);
        if ([role isEqual:@"AXWindow"] || [role isEqual:@"AXApplication"])
            break;
        if (![roles containsObject:role]) {
            node = attribute(item, kAXParentAttribute);
            continue;
        }
        id pos = attribute(item, kAXPositionAttribute), size = attribute(item, kAXSizeAttribute);
        CGRect r;
        if (pos && size && CFGetTypeID((__bridge CFTypeRef)pos) == AXValueGetTypeID() &&
            CFGetTypeID((__bridge CFTypeRef)size) == AXValueGetTypeID() &&
            AXValueGetValue((__bridge AXValueRef)pos, kAXValueCGPointType, &r.origin) &&
            AXValueGetValue((__bridge AXValueRef)size, kAXValueCGSizeType, &r.size) && contains(r, p) &&
            CGRectContainsRect(limit, r) && r.size.width >= 4 && r.size.height >= 4 &&
            r.size.width * r.size.height < 0.9 * limit.size.width * limit.size.height) {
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
    SNToolRecord = 6,
};

typedef NS_ENUM(NSInteger, SNRedactStyle) {
    SNRedactMosaic = 0,  // Clean screen-locked pixel mosaic
    SNRedactFrosted = 1, // Native-resolution clamped CoreImage Gaussian blur
    SNRedactSolid = 2,   // Irreversible opaque fill
};

@interface SNAnnotation : NSObject
@property SNTool kind;
@property SNRedactStyle redactStyle;
@property NSInteger sizeIndex, colorIndex;
@property CGFloat redactStrength, brushRadius;
@property CGPoint start, end;
@property BOOL mosaicRect;
@property(strong) NSMutableArray<NSValue *> *points;
@property(copy) NSString *text;
@property(strong) NSImage *cachedRedaction;
@property CGRect cachedDrawRect;
@property CGFloat cachedScale;
@end
@implementation SNAnnotation
@end

static NSColor *paletteColor(SNCaptureSession *s, NSInteger index) {
    if (!index) return s.frameColor ?: SNColorFromHex(@"#C7A96B");
    return SNColorFromHex(@[@"#C84B31",@"#6EA5A3",@"#5E9C76",@"#FFFFFF",@"#4A80B8"][MIN(5,MAX(1,index))-1]);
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
static CGFloat strengthFraction(CGFloat strength) {
    return clamp((strength - 0.15) / 0.85, 0, 1);
}
static CGFloat mosaicBlockForStrength(CGFloat strength) {
    CGFloat t = strengthFraction(strength);
    return round(4.0 + 16.0 * pow(t, 0.95));
}
static CGFloat frostedSigmaForStrength(CGFloat strength) {
    CGFloat t = strengthFraction(strength);
    return 2.5 + 19.5 * pow(t, 1.1);
}
static CGFloat mosaicBrushRadiusForStrength(CGFloat strength) {
    return round(14 + 22 * strengthFraction(strength));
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
    pt = 13.0;
    NSImage *base = SNSymbol(name, pt, NSFontWeightMedium);
    if (!base && [name isEqual:@"translate"]) base = SNSymbol(@"globe", pt, NSFontWeightMedium);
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

void SNDrawTranslations(NSArray *blocks, CGRect r) {
    CGFloat w = NSWidth(r), h = NSHeight(r);
    if (w < 8 || h < 8)
        return;
    [NSGraphicsContext saveGraphicsState];
    NSRectClip(r);
    NSAffineTransform *offset = [NSAffineTransform transform];
    [offset translateXBy:r.origin.x yBy:r.origin.y];
    [offset concat];
    r.origin = CGPointZero;
    for (NSDictionary *b in blocks) {
        NSString *translated = SNValue(b[@"translated_text"]);
        if (!translated.length)
            continue;
        CGFloat bx = [b[@"x"] doubleValue] * w;
        CGFloat by = [b[@"y"] doubleValue] * h;
        CGFloat bw = [b[@"width"] doubleValue] * w;
        CGFloat bh = [b[@"height"] doubleValue] * h;
        CGFloat lineH = [b[@"line_height"] doubleValue] * h;
        NSArray *bg = b[@"bg"], *fg = b[@"fg"];
        NSColor *bgColor =
            bg.count >= 3
                ? [NSColor colorWithSRGBRed:[bg[0] doubleValue] / 255.0
                                      green:[bg[1] doubleValue] / 255.0
                                       blue:[bg[2] doubleValue] / 255.0
                                      alpha:1.0]
                : [NSColor colorWithWhite:0.12 alpha:1.0];
        NSColor *fgColor =
            fg.count >= 3
                ? [NSColor colorWithSRGBRed:[fg[0] doubleValue] / 255.0
                                      green:[fg[1] doubleValue] / 255.0
                                       blue:[fg[2] doubleValue] / 255.0
                                      alpha:1.0]
                : NSColor.whiteColor;

        // Slightly pad mask box to completely cover original glyph overhangs.
        CGRect patch = NSIntersectionRect(r, NSMakeRect(bx - 3, by - 2, bw + 6, bh + 4));
        [bgColor setFill];
        [[NSBezierPath bezierPathWithRoundedRect:patch xRadius:2.5 yRadius:2.5] fill];

        // Allow translated text a little extra right/bottom breathing room when available.
        CGFloat availW = MAX(bw + 4, MIN(w - bx - 4, bw * 1.12));
        CGFloat availH = MAX(bh + 4, bh * 1.18);
        CGFloat fontSize = MAX(9.5, MIN(48.0, (lineH > 1.0 ? lineH : bh) * 0.84));
        NSMutableParagraphStyle *style = [NSMutableParagraphStyle new];
        style.lineBreakMode = NSLineBreakByWordWrapping;
        style.lineSpacing = MAX(1.0, fontSize * 0.12);
        NSDictionary *attrs = nil;
        CGRect measured = CGRectZero;
        while (fontSize >= 9.0) {
            attrs = @{
                NSFontAttributeName : [NSFont systemFontOfSize:fontSize weight:NSFontWeightRegular],
                NSForegroundColorAttributeName : fgColor,
                NSParagraphStyleAttributeName : style,
            };
            measured = [translated boundingRectWithSize:CGSizeMake(availW, CGFLOAT_MAX)
                                                options:NSStringDrawingUsesLineFragmentOrigin |
                                                        NSStringDrawingUsesFontLeading
                                             attributes:attrs];
            if (measured.size.height <= availH || fontSize <= 9.5)
                break;
            fontSize = MAX(9.0, fontSize - 1.0);
        }
        CGFloat drawY = by;
        if (measured.size.height < bh)
            drawY = by + (bh - measured.size.height) * 0.5;
        CGRect textBox = NSMakeRect(bx, drawY, availW, MAX(availH, measured.size.height + 2));
        [translated drawWithRect:textBox
                         options:NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading
                      attributes:attrs];
    }
    [NSGraphicsContext restoreGraphicsState];
}

static CGRect textBox(NSDictionary *line, CGRect r) {
    CGRect b = SNBounds(line);
    return CGRectMake(r.origin.x + b.origin.x * r.size.width, r.origin.y + b.origin.y * r.size.height,
                      b.size.width * r.size.width, b.size.height * r.size.height);
}

static BOOL isCJKOverlayChar(unichar ch) {
    return (ch >= 0x4E00 && ch <= 0x9FFF) || (ch >= 0x3400 && ch <= 0x4DBF) ||
           (ch >= 0x3000 && ch <= 0x30FF) || (ch >= 0xAC00 && ch <= 0xD7AF) ||
           (ch >= 0xFF00 && ch <= 0xFFEF);
}

static double fallbackOverlayCharWeight(unichar ch) {
    if (isCJKOverlayChar(ch))
        return 1.9;
    if (ch == ' ' || ch == 'i' || ch == 'l' || ch == 'I' || ch == '.' || ch == ',' || ch == ':' ||
        ch == ';' || ch == '\'' || ch == '!' || ch == '|')
        return 0.55;
    if (ch == 'm' || ch == 'w' || ch == 'M' || ch == 'W')
        return 1.3;
    return 1.0;
}

static void drawReaderSymbol(NSString *name, CGRect box, CGFloat pt, NSColor *tint) {
    NSImage *base = SNSymbol(name, pt, NSFontWeightMedium);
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

@interface SNTextSelection ()
@property(weak) SNCaptureSession *capture;
@property NSUInteger copyToken;
@end

@implementation SNTextSelection
- (instancetype)init {
    if ((self = [super init])) {
        _anchor = _focus = _hoverLine = _hoverButton = -1;
        _avoidRect = CGRectZero;
    }
    return self;
}
- (NSInteger)rowOfLine:(NSInteger)i {
    if (i < 0 || i >= (NSInteger)_lines.count)
        return -1;
    NSNumber *row = _lines[i][@"row"];
    return row ? row.integerValue : i;
}
- (NSColor *)selectionTintWithAlpha:(CGFloat)alpha {
    NSColor *c = [_accentColor colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
    BOOL useBlue = !c || (c.saturationComponent < 0.14 && c.brightnessComponent > 0.72) ||
                   c.brightnessComponent < 0.15;
    if (useBlue)
        return [NSColor colorWithSRGBRed:0.22 green:0.55 blue:1.0 alpha:alpha];
    return [c colorWithAlphaComponent:alpha];
}
- (CGFloat)stopAtChar:(NSUInteger)idx line:(NSInteger)i {
    if (i < 0 || i >= (NSInteger)_lines.count)
        return 0.0;
    NSString *text = _lines[i][@"text"];
    NSUInteger len = text.length;
    if (!len || idx == 0)
        return 0.0;
    if (idx >= len)
        return 1.0;
    NSArray *stops = _lines[i][@"stops"];
    if ([stops isKindOfClass:NSArray.class] && stops.count == len + 1)
        return clamp([stops[idx] doubleValue], 0.0, 1.0);
    double total = 0.0, acc = 0.0;
    for (NSUInteger k = 0; k < len; k++) {
        double w = fallbackOverlayCharWeight([text characterAtIndex:k]);
        total += w;
        if (k < idx)
            acc += w;
    }
    return total > 0.0 ? clamp(acc / total, 0.0, 1.0) : (CGFloat)idx / (CGFloat)len;
}
- (NSInteger)lineAt:(CGPoint)p rect:(CGRect)r nearest:(BOOL)nearest {
    if (!_lines.count)
        return -1;
    if (!nearest) {
        CGFloat best = CGFLOAT_MAX;
        NSInteger hit = -1;
        for (NSUInteger i = 0; i < _lines.count; i++) {
            CGRect b = textBox(_lines[i], r);
            if (!CGRectContainsPoint(CGRectInset(b, -4.0, -3.0), p))
                continue;
            CGFloat d = hypot(p.y - CGRectGetMidY(b), p.x - clamp(p.x, CGRectGetMinX(b), CGRectGetMaxX(b)));
            if (d < best) {
                hit = (NSInteger)i;
                best = d;
            }
        }
        return hit;
    }
    // Prefer blocks whose vertical band contains p.y so horizontal drags stay on the active row.
    CGFloat bestRowScore = CGFLOAT_MAX;
    NSInteger rowHit = -1;
    CGFloat topY = CGFLOAT_MAX, bottomY = -CGFLOAT_MAX;
    for (NSUInteger i = 0; i < _lines.count; i++) {
        CGRect b = textBox(_lines[i], r);
        topY = MIN(topY, NSMinY(b));
        bottomY = MAX(bottomY, NSMaxY(b));
        if (p.y >= NSMinY(b) - 4.0 && p.y <= NSMaxY(b) + 4.0) {
            CGFloat dx = fabs(p.x - clamp(p.x, NSMinX(b), NSMaxX(b)));
            CGFloat dy = fabs(p.y - CGRectGetMidY(b));
            CGFloat score = dx * 2.0 + dy;
            if (score < bestRowScore) {
                bestRowScore = score;
                rowHit = (NSInteger)i;
            }
        }
    }
    if (rowHit >= 0)
        return rowHit;
    if (p.y < topY)
        return 0;
    if (p.y > bottomY)
        return (NSInteger)_lines.count - 1;
    CGFloat best = CGFLOAT_MAX;
    NSInteger hit = -1;
    for (NSUInteger i = 0; i < _lines.count; i++) {
        CGRect b = textBox(_lines[i], r);
        CGFloat dy = fabs(p.y - clamp(p.y, NSMinY(b), NSMaxY(b)));
        CGFloat dx = fabs(p.x - clamp(p.x, NSMinX(b), NSMaxX(b)));
        CGFloat score = dy * 4.0 + dx;
        if (score < best) {
            best = score;
            hit = (NSInteger)i;
        }
    }
    return hit;
}
- (NSRange)rangeForLine:(NSInteger)i {
    if (i < 0 || i >= (NSInteger)_lines.count)
        return NSMakeRange(0, 0);
    NSString *text = _lines[i][@"text"];
    NSUInteger len = text.length;
    if (!len || _anchor < 0 || _focus < 0 || i < MIN(_anchor, _focus) || i > MAX(_anchor, _focus))
        return NSMakeRange(0, 0);
    if (!_dragged)
        return NSMakeRange(0, len);
    BOOL forward = _anchor < _focus || (_anchor == _focus && _start.x <= _end.x);
    CGFloat left = i == MIN(_anchor, _focus) ? (forward ? _start.x : _end.x) : 0.0;
    CGFloat right = i == MAX(_anchor, _focus) ? (forward ? _end.x : _start.x) : 1.0;
    if (right <= left + 1e-4)
        return NSMakeRange(0, 0);
    NSUInteger a = 0;
    while (a < len) {
        CGFloat mid = 0.5 * ([self stopAtChar:a line:i] + [self stopAtChar:a + 1 line:i]);
        if (mid >= left - 1e-4)
            break;
        a++;
    }
    NSUInteger b = len;
    while (b > a) {
        CGFloat mid = 0.5 * ([self stopAtChar:b - 1 line:i] + [self stopAtChar:b line:i]);
        if (mid <= right + 1e-4)
            break;
        b--;
    }
    return b > a ? [text rangeOfComposedCharacterSequencesForRange:NSMakeRange(a, b - a)]
                 : NSMakeRange(0, 0);
}
- (NSString *)joinSelected:(BOOL)all {
    NSMutableString *out = [NSMutableString string];
    NSInteger lastRow = -1;
    for (NSInteger i = 0; i < (NSInteger)_lines.count; i++) {
        NSString *text = _lines[i][@"text"];
        if (!text.length)
            continue;
        NSString *seg = nil;
        if (all) {
            seg = text;
        } else {
            NSRange range = [self rangeForLine:i];
            if (!range.length)
                continue;
            seg = [text substringWithRange:range];
        }
        if (!seg.length)
            continue;
        NSInteger row = [self rowOfLine:i];
        if (out.length) {
            if (row == lastRow) {
                unichar prev = [out characterAtIndex:out.length - 1];
                unichar next = [seg characterAtIndex:0];
                if (prev != ' ' && next != ' ' && !(isCJKOverlayChar(prev) && isCJKOverlayChar(next)))
                    [out appendString:@" "];
            } else {
                [out appendString:@"\n"];
            }
        }
        [out appendString:seg];
        lastRow = row;
    }
    return out;
}
- (NSString *)selectedText {
    return [self joinSelected:NO];
}
- (NSString *)allText {
    return [self joinSelected:YES];
}
- (BOOL)hasSelection {
    if (_anchor < 0 || _focus < 0 || !_lines.count)
        return NO;
    NSInteger lo = MAX(0, MIN(_anchor, _focus));
    NSInteger hi = MIN((NSInteger)_lines.count - 1, MAX(_anchor, _focus));
    for (NSInteger i = lo; i <= hi; i++) {
        if ([self rangeForLine:i].length > 0)
            return YES;
    }
    return NO;
}
- (BOOL)isAllSelected {
    return _lines.count > 0 && !_dragged && _anchor == 0 && _focus == (NSInteger)_lines.count - 1;
}
- (void)selectAll:(NSView *)view {
    if (!_lines.count)
        return;
    _anchor = 0;
    _focus = (NSInteger)_lines.count - 1;
    _dragged = NO;
    _selecting = NO;
    view.needsDisplay = YES;
}
- (void)clearSelection:(NSView *)view {
    _anchor = _focus = -1;
    _dragged = NO;
    _selecting = NO;
    view.needsDisplay = YES;
}
- (void)releaseDrag {
    _selecting = NO;
}
- (void)copy:(NSString *)text view:(NSView *)view {
    if (!text.length)
        return;
    NSPasteboard *pb = NSPasteboard.generalPasteboard;
    [pb clearContents];
    if (![pb setString:text forType:NSPasteboardTypeString])
        return;
    _copied = text;
    NSUInteger token = ++_copyToken;
    SNCaptureSession *capture = self.capture;
    if (capture)
        SNEmit(capture.ctx, @{@"kind" : @"text_copied", @"text" : text, @"source" : capture.source ?: NSNull.null});
    if (self.onCopied)
        self.onCopied(text);
    view.needsDisplay = YES;
    __weak SNTextSelection *weakSelf = self;
    __weak NSView *weakView = view;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 900 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        SNTextSelection *strong = weakSelf;
        if (!strong || strong.copyToken != token)
            return;
        strong.copied = nil;
        weakView.needsDisplay = YES;
    });
}
- (void)copySelection:(NSView *)view {
    [self copy:self.selectedText view:view];
}
- (void)copyAll:(NSView *)view {
    [self copy:self.allText view:view];
}
- (CGRect)selectedRectForLine:(NSInteger)i inRect:(CGRect)r {
    NSRange range = [self rangeForLine:i];
    if (!range.length)
        return CGRectZero;
    CGRect b = textBox(_lines[i], r);
    CGFloat x0 = NSMinX(b) + [self stopAtChar:range.location line:i] * NSWidth(b);
    CGFloat x1 = NSMinX(b) + [self stopAtChar:NSMaxRange(range) line:i] * NSWidth(b);
    return CGRectMake(x0, NSMinY(b), MAX(4.0, x1 - x0), NSHeight(b));
}
- (CGFloat)measurePillSegmentLabel:(NSString *)label hasIcon:(BOOL)hasIcon {
    if (!label.length)
        return 28.0;
    NSDictionary *attrs = @{NSFontAttributeName : [NSFont systemFontOfSize:11.5 weight:NSFontWeightMedium]};
    CGFloat textW = ceil([label sizeWithAttributes:attrs].width);
    return (hasIcon ? 15.0 : 0.0) + textW + 16.0;
}
- (CGRect)placePillSize:(CGSize)sz
              preferred:(CGPoint)pref
              alternate:(CGPoint)alt
                 bounds:(CGRect)bounds {
    CGFloat pad = 4.0;
    CGFloat minX = NSMinX(bounds) + pad;
    CGFloat maxX = MAX(minX, NSMaxX(bounds) - sz.width - pad);
    CGFloat minY = NSMinY(bounds) + pad;
    CGFloat maxY = MAX(minY, NSMaxY(bounds) - sz.height - pad);
    CGRect avoid = CGRectIsEmpty(_avoidRect) ? CGRectZero : CGRectInset(_avoidRect, -4.0, -4.0);
    CGRect cand = CGRectMake(clamp(pref.x, minX, maxX), pref.y, sz.width, sz.height);
    BOOL prefFits = cand.origin.y >= minY && cand.origin.y <= maxY &&
                    (CGRectIsEmpty(avoid) || !CGRectIntersectsRect(cand, avoid));
    if (prefFits)
        return cand;
    CGRect altCand = CGRectMake(clamp(alt.x, minX, maxX), alt.y, sz.width, sz.height);
    BOOL altFits = altCand.origin.y >= minY && altCand.origin.y <= maxY &&
                   (CGRectIsEmpty(avoid) || !CGRectIntersectsRect(altCand, avoid));
    if (altFits)
        return altCand;
    cand.origin.y = clamp(cand.origin.y, minY, maxY);
    if (!CGRectIsEmpty(avoid) && CGRectIntersectsRect(cand, avoid)) {
        CGFloat above = NSMinY(avoid) - sz.height - 4.0;
        CGFloat below = NSMaxY(avoid) + 4.0;
        if (above >= minY)
            cand.origin.y = above;
        else if (below <= maxY)
            cand.origin.y = below;
    }
    return cand;
}
- (NSArray *)buttons:(CGRect)r bounds:(CGRect)bounds {
    if (_selecting)
        return @[];
    if (CGRectIsEmpty(bounds))
        bounds = r;
    NSMutableArray *items = [NSMutableArray array];
    BOOL en = _english;
    CGFloat availW = NSWidth(bounds) - 8.0;

    for (NSDictionary *code in _codes) {
        CGRect b = textBox(code, r);
        NSString *text = code[@"text"];
        if (!text.length)
            continue;
        NSURL *url = [NSURL URLWithString:text];
        BOOL link = url.host.length && [@[ @"http", @"https" ] containsObject:url.scheme.lowercaseString];
        BOOL copiedCode = [_copied isEqual:text];
        NSString *copyLabel = copiedCode ? (en ? @"Copied" : @"已复制") : (en ? @"Copy QR" : @"复制码");
        NSString *openLabel = en ? @"Open" : @"打开";
        BOOL compact = availW < (link ? 132.0 : 80.0);
        CGFloat h = 28.0;
        CGFloat w0 = compact ? 28.0 : [self measurePillSegmentLabel:copyLabel hasIcon:YES];
        CGFloat w1 = link ? (compact ? 28.0 : [self measurePillSegmentLabel:openLabel hasIcon:YES]) : 0.0;
        CGFloat totalW = w0 + (link ? (1.0 + w1) : 0.0);
        CGRect pill = [self placePillSize:CGSizeMake(totalW, h)
                                preferred:CGPointMake(NSMidX(b) - totalW / 2.0, NSMaxY(b) + 6.0)
                                alternate:CGPointMake(NSMidX(b) - totalW / 2.0, NSMinY(b) - h - 6.0)
                                   bounds:bounds];
        [items addObject:@{
            @"box" : SNRect(CGRectMake(pill.origin.x, pill.origin.y, w0, h)),
            @"group" : SNRect(pill),
            @"groupIndex" : @0,
            @"action" : @"copy",
            @"icon" : copiedCode ? @"checkmark" : @"doc.on.doc",
            @"label" : compact ? @"" : copyLabel,
            @"text" : text,
            @"tip" : text,
        }];
        if (link) {
            [items addObject:@{
                @"box" : SNRect(CGRectMake(pill.origin.x + w0 + 1.0, pill.origin.y, w1, h)),
                @"group" : SNRect(pill),
                @"groupIndex" : @1,
                @"action" : @"open",
                @"icon" : @"arrow.up.right",
                @"label" : compact ? @"" : openLabel,
                @"url" : url,
                @"tip" : text,
            }];
        }
    }

    NSString *selection = self.selectedText;
    if (selection.length) {
        NSInteger lo = MAX(0, MIN(_anchor, _focus));
        NSInteger hi = MIN((NSInteger)_lines.count - 1, MAX(_anchor, _focus));
        CGRect firstSel = CGRectZero, lastSel = CGRectZero;
        for (NSInteger i = lo; i <= hi; i++) {
            CGRect sb = [self selectedRectForLine:i inRect:r];
            if (CGRectIsEmpty(sb))
                continue;
            if (CGRectIsEmpty(firstSel))
                firstSel = sb;
            lastSel = sb;
        }
        if (CGRectIsEmpty(firstSel))
            firstSel = lastSel = textBox(_lines[hi], r);
        BOOL copiedSel = [_copied isEqual:selection];
        BOOL allSel = [self isAllSelected];
        NSString *copyLabel = copiedSel ? (en ? @"Copied" : @"已复制") : (en ? @"Copy" : @"复制");
        NSString *secLabel = allSel ? (en ? @"Clear" : @"清除") : (en ? @"All" : @"全选");
        NSString *secAction = allSel ? @"clear" : @"select_all";
        NSString *secIcon = allSel ? @"xmark" : @"text.badge.checkmark";
        BOOL compact = availW < 120.0;
        CGFloat h = 28.0;
        CGFloat w0 = compact ? 28.0 : [self measurePillSegmentLabel:copyLabel hasIcon:YES];
        CGFloat w1 = compact ? 28.0 : [self measurePillSegmentLabel:secLabel hasIcon:NO];
        CGFloat totalW = w0 + 1.0 + w1;
        CGRect pill = [self placePillSize:CGSizeMake(totalW, h)
                                preferred:CGPointMake(NSMaxX(lastSel) - totalW, NSMaxY(lastSel) + 6.0)
                                alternate:CGPointMake(NSMaxX(firstSel) - totalW, NSMinY(firstSel) - h - 6.0)
                                   bounds:bounds];
        [items addObject:@{
            @"box" : SNRect(CGRectMake(pill.origin.x, pill.origin.y, w0, h)),
            @"group" : SNRect(pill),
            @"groupIndex" : @0,
            @"action" : @"copy",
            @"icon" : copiedSel ? @"checkmark" : @"doc.on.doc",
            @"label" : compact ? @"" : copyLabel,
            @"text" : selection,
            @"compact" : @(compact),
        }];
        [items addObject:@{
            @"box" : SNRect(CGRectMake(pill.origin.x + w0 + 1.0, pill.origin.y, w1, h)),
            @"group" : SNRect(pill),
            @"groupIndex" : @1,
            @"action" : secAction,
            @"icon" : secIcon,
            @"label" : compact ? @"" : secLabel,
            @"compact" : @(compact),
        }];
    } else if (_lines.count > 0) {
        // Place "Copy all" strictly outside the selection rect (only when bounds has exterior margin,
        // e.g. capture overlay) so it never covers image text on compact selections or pin windows.
        NSString *all = self.allText;
        if (all.length && NSWidth(r) >= 220.0) {
            BOOL copiedAll = [_copied isEqual:all];
            NSString *label = copiedAll ? (en ? @"Copied" : @"已复制") : (en ? @"Copy all" : @"复制全部");
            CGFloat h = 26.0;
            CGFloat w = [self measurePillSegmentLabel:label hasIcon:YES];
            CGRect avoid = CGRectIsEmpty(_avoidRect) ? CGRectZero : CGRectInset(_avoidRect, -4.0, -4.0);
            CGFloat minX = NSMinX(bounds) + 4.0;
            CGFloat maxX = MAX(minX, NSMaxX(bounds) - w - 4.0);
            CGFloat x = clamp(NSMaxX(r) - w, minX, maxX);
            CGRect above = CGRectMake(x, NSMinY(r) - h - 6.0, w, h);
            CGRect below = CGRectMake(x, NSMaxY(r) + 6.0, w, h);
            BOOL aboveOk = NSMinY(above) >= NSMinY(bounds) + 4.0 &&
                           (CGRectIsEmpty(avoid) || !CGRectIntersectsRect(above, avoid));
            BOOL belowOk = NSMaxY(below) <= NSMaxY(bounds) - 4.0 &&
                           (CGRectIsEmpty(avoid) || !CGRectIntersectsRect(below, avoid));
            if (aboveOk || belowOk) {
                CGRect pill = aboveOk ? above : below;
                [items addObject:@{
                    @"box" : SNRect(pill),
                    @"group" : SNRect(pill),
                    @"groupIndex" : @0,
                    @"action" : @"copy_all",
                    @"icon" : copiedAll ? @"checkmark" : @"doc.on.doc",
                    @"label" : label,
                    @"text" : all,
                    @"compact" : @NO,
                }];
            }
        }
    }
    return items;
}
- (NSArray *)buttons:(CGRect)r {
    return [self buttons:r bounds:r];
}
- (NSInteger)hitButton:(CGPoint)p inRect:(CGRect)r bounds:(CGRect)bounds {
    NSArray *items = [self buttons:r bounds:bounds];
    for (NSInteger i = 0; i < (NSInteger)items.count; i++) {
        if (CGRectContainsPoint(SNBounds(items[i][@"box"]), p))
            return i;
    }
    return -1;
}
- (BOOL)hover:(CGPoint)p inRect:(CGRect)r bounds:(CGRect)bounds {
    NSInteger nextBtn = _selecting ? -1 : [self hitButton:p inRect:r bounds:bounds];
    NSInteger nextLine = (_selecting || nextBtn >= 0) ? -1 : [self lineAt:p rect:r nearest:NO];
    BOOL changed = (nextBtn != _hoverButton) || (nextLine != _hoverLine);
    _hoverButton = nextBtn;
    _hoverLine = nextLine;
    return changed;
}
- (void)draw:(CGRect)r bounds:(CGRect)bounds {
    if (CGRectIsEmpty(bounds))
        bounds = r;
    // 1) Draw text hover / selection highlights strictly inside r using SourceOver (never NSRectFill!).
    [NSGraphicsContext saveGraphicsState];
    NSRectClip(r);
    if (_hoverLine >= 0 && _hoverLine < (NSInteger)_lines.count && !_selecting && _hoverButton < 0) {
        NSString *ht = _lines[_hoverLine][@"text"];
        NSRange hr = [self rangeForLine:_hoverLine];
        if (ht.length && hr.length < ht.length) {
            CGRect hb = CGRectInset(textBox(_lines[_hoverLine], r), -2.0, -1.0);
            [[self selectionTintWithAlpha:0.10] setFill];
            [[NSBezierPath bezierPathWithRoundedRect:hb xRadius:3.0 yRadius:3.0] fill];
            [[self selectionTintWithAlpha:0.45] setFill];
            [[NSBezierPath bezierPathWithRect:NSMakeRect(NSMinX(hb) + 1.0, NSMaxY(hb) - 1.0,
                                                         MAX(0.0, NSWidth(hb) - 2.0), 1.0)] fill];
        }
    }
    NSColor *selFill = [self selectionTintWithAlpha:0.30];
    for (NSInteger i = 0; i < (NSInteger)_lines.count; i++) {
        CGRect sb = [self selectedRectForLine:i inRect:r];
        if (CGRectIsEmpty(sb))
            continue;
        CGRect hi = CGRectInset(sb, -1.0, -1.0);
        [selFill setFill];
        [[NSBezierPath bezierPathWithRoundedRect:hi xRadius:3.0 yRadius:3.0] fill];
    }
    for (NSDictionary *code in _codes) {
        CGRect cb = textBox(code, r);
        if (CGRectIsEmpty(cb))
            continue;
        [[self selectionTintWithAlpha:0.85] setStroke];
        NSBezierPath *qr = [NSBezierPath bezierPathWithRoundedRect:cb xRadius:4.0 yRadius:4.0];
        qr.lineWidth = 1.5;
        [qr stroke];
    }
    [NSGraphicsContext restoreGraphicsState];

    // 2) Draw unclipped flat action pills clamped to bounds.
    NSArray *items = [self buttons:r bounds:bounds];
    if (!items.count)
        return;
    [NSGraphicsContext saveGraphicsState];
    NSRectClip(bounds);
    for (NSDictionary *item in items) {
        if ([item[@"groupIndex"] integerValue] == 0)
            plate(SNBounds(item[@"group"]), 7.0);
    }
    NSColor *accentSolid = [self selectionTintWithAlpha:1.0];
    for (NSInteger idx = 0; idx < (NSInteger)items.count; idx++) {
        NSDictionary *item = items[idx];
        CGRect b = SNBounds(item[@"box"]);
        CGRect pill = SNBounds(item[@"group"]);
        if ([item[@"groupIndex"] integerValue] > 0) {
            [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
            [[NSBezierPath bezierPathWithRect:NSMakeRect(round(NSMinX(b) - 0.5), NSMinY(pill) + 6.0, 1.0,
                                                         MAX(0.0, NSHeight(pill) - 12.0))] fill];
        }
        if (idx == _hoverButton) {
            [[NSColor colorWithWhite:1.0 alpha:0.15] setFill];
            [[NSBezierPath bezierPathWithRoundedRect:CGRectInset(b, 2.5, 2.5) xRadius:5.0 yRadius:5.0] fill];
        }
        BOOL isCopied = item[@"text"] && [_copied isEqual:item[@"text"]];
        NSColor *tint = isCopied ? accentSolid : [NSColor colorWithWhite:1.0 alpha:0.95];
        NSString *label = item[@"label"];
        NSString *icon = item[@"icon"];
        if (label.length) {
            NSDictionary *attrs = @{
                NSFontAttributeName : [NSFont systemFontOfSize:11.5 weight:NSFontWeightMedium],
                NSForegroundColorAttributeName : tint,
            };
            CGSize tsz = [label sizeWithAttributes:attrs];
            BOOL showIcon = icon.length && ![item[@"action"] isEqual:@"select_all"] &&
                            ![item[@"action"] isEqual:@"clear"];
            CGFloat iconW = showIcon ? 13.0 : 0.0;
            CGFloat gap = showIcon ? 4.0 : 0.0;
            CGFloat contentW = iconW + gap + tsz.width;
            CGFloat x0 = round(NSMidX(b) - contentW / 2.0);
            if (showIcon)
                drawReaderSymbol(icon, CGRectMake(x0, NSMinY(b), iconW, NSHeight(b)), 11.5, tint);
            [label drawAtPoint:NSMakePoint(x0 + iconW + gap, round(NSMidY(b) - tsz.height / 2.0))
                withAttributes:attrs];
        } else if (icon.length) {
            drawReaderSymbol(icon, b, 12.0, tint);
        }
    }
    [NSGraphicsContext restoreGraphicsState];
}
- (void)draw:(CGRect)r {
    [self draw:r bounds:r];
}
- (CGFloat)fraction:(CGFloat)x line:(NSInteger)i rect:(CGRect)r {
    CGRect b = textBox(_lines[i], r);
    return clamp((x - NSMinX(b)) / MAX(1.0, NSWidth(b)), 0.0, 1.0);
}
- (BOOL)press:(CGPoint)p inRect:(CGRect)r bounds:(CGRect)bounds clickCount:(NSInteger)clicks view:(NSView *)view {
    _pressPoint = p;
    _selecting = NO;
    NSInteger hitBtn = [self hitButton:p inRect:r bounds:bounds];
    if (hitBtn >= 0) {
        NSArray *items = [self buttons:r bounds:bounds];
        if (hitBtn < (NSInteger)items.count) {
            NSDictionary *item = items[hitBtn];
            NSString *action = item[@"action"];
            if (item[@"url"]) {
                [NSWorkspace.sharedWorkspace openURL:item[@"url"]];
            } else if ([action isEqual:@"select_all"]) {
                [self selectAll:view];
            } else if ([action isEqual:@"clear"]) {
                [self clearSelection:view];
            } else if ([action isEqual:@"copy_all"]) {
                [self copyAll:view];
            } else {
                [self copy:item[@"text"] view:view];
            }
            return YES;
        }
    }
    NSInteger hit = [self lineAt:p rect:r nearest:NO];
    if (clicks >= 2 && hit >= 0) {
        NSInteger targetRow = [self rowOfLine:hit];
        NSInteger first = hit, last = hit;
        while (first > 0 && [self rowOfLine:first - 1] == targetRow)
            first--;
        while (last + 1 < (NSInteger)_lines.count && [self rowOfLine:last + 1] == targetRow)
            last++;
        _anchor = first;
        _focus = last;
        _dragged = NO;
        _selecting = NO;
        [self copy:self.selectedText view:view];
        view.needsDisplay = YES;
        return NO;
    }
    _anchor = _focus = hit;
    _dragged = NO;
    _selecting = (_lines.count > 0);
    if (_anchor >= 0)
        _start = _end = CGPointMake([self fraction:p.x line:_anchor rect:r], p.y);
    else
        _start = _end = CGPointZero;
    view.needsDisplay = YES;
    return NO;
}
- (void)press:(CGPoint)p inRect:(CGRect)r view:(NSView *)view {
    [self press:p inRect:r bounds:r clickCount:1 view:view];
}
- (void)drag:(CGPoint)p inRect:(CGRect)r {
    if (!_selecting || !_lines.count)
        return;
    if (!_dragged && hypot(p.x - _pressPoint.x, p.y - _pressPoint.y) < 3.0)
        return;
    if (_anchor < 0) {
        _anchor = [self lineAt:_pressPoint rect:r nearest:YES];
        if (_anchor < 0)
            return;
        _start = CGPointMake([self fraction:_pressPoint.x line:_anchor rect:r], _pressPoint.y);
    }
    NSInteger target = [self lineAt:p rect:r nearest:YES];
    if (target < 0)
        return;
    _focus = target;
    _end = CGPointMake([self fraction:p.x line:_focus rect:r], p.y);
    _dragged = YES;
}
@end

static CGPoint handle(CGRect r, int i) {
    return CGPointMake(NSMinX(r) + i % 3 * r.size.width / 2, NSMinY(r) + i / 3 * r.size.height / 2);
}

static const CGFloat kBarCell = 30.0;
static const CGFloat kBarPad = 4.0;
static const CGFloat kBarGap = 7.0;
static const CGFloat kBarH = 34.0;
static const NSInteger kBarCount = 14;
static const CGFloat kBarW = kBarPad * 2 + kBarCell * kBarCount + kBarGap * 4;
static const CGFloat kSubH = 34.0;

@interface SNOverlay : NSView <NSTextFieldDelegate>
@property(weak) SNCaptureSession *capture;
@property(strong) CALayer *background;
@property BOOL wasAffected;
@property(strong) NSImage *image;
@property(strong) NSData *data;
@property(copy) NSString *displayID;
@property CGSize pixels;
@property CGRect screen, work, initial, bar, subBar, sliderRect;
@property CGPoint start;
@property int drag;
@property NSInteger hoveredAction;
@property(copy) NSString *hoveredSubTip;
@property CGRect hoveredSubRect;
@property BOOL down, draggingSlider, readerDragging;
@property(strong) SNAnnotation *draft;
@property(strong) NSTextField *textEditor;
@property CGPoint textAnchor;
@property(copy) NSArray<NSValue *> *parents;
@property NSInteger depth;
@property CGPoint latch;
@property(copy) NSNumber *hoverWindow;
@property CGRect manualRegion;
@property CGFloat wheelDelta;
- (void)commitTextEditor;
- (void)cancelTextEditor;
@end

static SNOverlay *overlayForPanel(NSPanel *panel) {
    NSView *host = panel.contentView;
    return (SNOverlay *)([host isKindOfClass:SNOverlay.class] ? host : host.subviews.firstObject);
}

void SNRefreshOverlays(SNCaptureSession *s) {
    for (NSPanel *panel in s.panels) {
        SNOverlay *view = overlayForPanel(panel);
        BOOL affected = contains(view.screen, s.cursor) || CGRectIntersectsRect(view.screen, s.selection);
        if (affected || view.wasAffected)
            view.needsDisplay = YES;
        view.wasAffected = affected;
    }
}

// Average the physical pixels cleanly in each mosaic tile, including tiles straddling a
// display boundary. Clamps out-of-screen cells to the nearest display edge.
static void sampleCell(SNCaptureSession *session, CGRect cell, uint8_t *rgba) {
    uint64_t sum[3] = {0}, count = 0;
    for (NSPanel *panel in session.panels) {
        SNOverlay *v = overlayForPanel(panel);
        CGRect r = CGRectIntersection(cell, v.screen);
        if (CGRectIsEmpty(r))
            continue;
        CGFloat sx = v.pixels.width / v.screen.size.width;
        CGFloat sy = v.pixels.height / v.screen.size.height;
        NSInteger x0 = MAX(0, floor((CGRectGetMinX(r) - v.screen.origin.x) * sx));
        NSInteger y0 = MAX(0, floor((CGRectGetMinY(r) - v.screen.origin.y) * sy));
        NSInteger x1 = MIN(v.pixels.width, ceil((CGRectGetMaxX(r) - v.screen.origin.x) * sx));
        NSInteger y1 = MIN(v.pixels.height, ceil((CGRectGetMaxY(r) - v.screen.origin.y) * sy));
        const uint8_t *bytes = v.data.bytes;
        for (NSInteger y = y0; y < y1; y++) {
            const uint8_t *p = bytes + (y * (NSInteger)v.pixels.width + x0) * 4;
            for (NSInteger x = x0; x < x1; x++, p += 4) {
                sum[0] += p[2];
                sum[1] += p[1];
                sum[2] += p[0];
                count++;
            }
        }
    }
    if (!count && session.panels.count) {
        CGPoint mid = CGPointMake(CGRectGetMidX(cell), CGRectGetMidY(cell));
        SNOverlay *best = nil;
        CGFloat bestDist = CGFLOAT_MAX;
        for (NSPanel *panel in session.panels) {
            SNOverlay *v = overlayForPanel(panel);
            CGFloat cx = clamp(mid.x, CGRectGetMinX(v.screen), CGRectGetMaxX(v.screen));
            CGFloat cy = clamp(mid.y, CGRectGetMinY(v.screen), CGRectGetMaxY(v.screen));
            CGFloat d = hypot(mid.x - cx, mid.y - cy);
            if (d < bestDist) {
                bestDist = d;
                best = v;
            }
        }
        if (best && best.data.length >= 4 && best.pixels.width > 0 && best.pixels.height > 0) {
            CGFloat sx = best.pixels.width / best.screen.size.width;
            CGFloat sy = best.pixels.height / best.screen.size.height;
            NSInteger px = (NSInteger)clamp(floor((mid.x - best.screen.origin.x) * sx), 0, best.pixels.width - 1);
            NSInteger py = (NSInteger)clamp(floor((mid.y - best.screen.origin.y) * sy), 0, best.pixels.height - 1);
            const uint8_t *p = (const uint8_t *)best.data.bytes + (py * (NSInteger)best.pixels.width + px) * 4;
            rgba[0] = p[2];
            rgba[1] = p[1];
            rgba[2] = p[0];
            rgba[3] = 255;
            return;
        }
    }
    for (int c = 0; c < 3; c++) {
        double avg = count ? (double)sum[c] / count : 128;
        rgba[c] = (uint8_t)clamp(lround(avg), 0, 255);
    }
    rgba[3] = 255;
}

static CGRect redactBounds(SNAnnotation *ann) {
    if (ann.mosaicRect) {
        return CGRectStandardize(
            CGRectMake(ann.start.x, ann.start.y, ann.end.x - ann.start.x, ann.end.y - ann.start.y));
    }
    if (!ann.points.count)
        return CGRectZero;
    CGFloat rad = ann.brushRadius;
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
    CGFloat rad = ann.brushRadius;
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

// Native-resolution, screen-locked, 3-sigma padded CoreImage Gaussian blur (clean Snipaste-style
// optical blur with zero veil, zero grain, zero drag flicker, and zero seam on overlapping regions).
static NSImage *buildGaussianBlur(SNCaptureSession *session, SNAnnotation *ann, CGRect bounds) {
    CGFloat scale = 1.0;
    SNOverlay *singlePanel = nil;
    NSInteger panelHits = 0;
    for (NSPanel *panel in session.panels) {
        SNOverlay *v = overlayForPanel(panel);
        if (CGRectIntersectsRect(v.screen, bounds) && v.screen.size.width > 0 && v.screen.size.height > 0) {
            scale = MAX(scale, v.pixels.width / v.screen.size.width);
            singlePanel = v;
            panelHits++;
        }
    }

    NSInteger px0 = (NSInteger)floor(CGRectGetMinX(bounds) * scale);
    NSInteger py0 = (NSInteger)floor(CGRectGetMinY(bounds) * scale);
    NSInteger px1 = (NSInteger)ceil(CGRectGetMaxX(bounds) * scale);
    NSInteger py1 = (NSInteger)ceil(CGRectGetMaxY(bounds) * scale);
    size_t w = (size_t)MAX(1, px1 - px0);
    size_t h = (size_t)MAX(1, py1 - py0);
    CGRect drawRect = CGRectMake(px0 / scale, py0 / scale, w / scale, h / scale);

    if (ann.cachedRedaction && CGRectEqualToRect(ann.cachedDrawRect, drawRect) && ann.cachedScale == scale)
        return ann.cachedRedaction;
    ann.cachedDrawRect = drawRect;
    ann.cachedScale = scale;

    CGFloat sigmaPt = frostedSigmaForStrength(ann.redactStrength);
    CGFloat sigmaPx = MAX(1.0, sigmaPt * scale);
    NSInteger padPx = (NSInteger)ceil(sigmaPx * 3.0);
    size_t totW = w + (size_t)(padPx * 2);
    size_t totH = h + (size_t)(padPx * 2);
    if (totW > 16384 || totH > 16384 || totW > 134217728 / totH)
        return nil;

    NSMutableData *padded = [NSMutableData dataWithLength:totW * totH * 4];
    uint32_t *dst = (uint32_t *)padded.mutableBytes;

    BOOL fastSingle =
        (panelHits == 1 && singlePanel && singlePanel.data.length >= 4 &&
         fabs(singlePanel.pixels.width / singlePanel.screen.size.width - scale) < 1e-3 &&
         fabs(singlePanel.pixels.height / singlePanel.screen.size.height - scale) < 1e-3);

    if (fastSingle) {
        NSInteger vPx0 = (NSInteger)llround(singlePanel.screen.origin.x * scale);
        NSInteger vPy0 = (NSInteger)llround(singlePanel.screen.origin.y * scale);
        NSInteger vW = (NSInteger)singlePanel.pixels.width;
        NSInteger vH = (NSInteger)singlePanel.pixels.height;
        const uint32_t *src = (const uint32_t *)singlePanel.data.bytes;
        NSInteger reqX0 = px0 - padPx - vPx0;
        NSInteger reqY0 = py0 - padPx - vPy0;
        for (size_t ry = 0; ry < totH; ry++) {
            NSInteger sy = MAX(0, MIN(vH - 1, reqY0 + (NSInteger)ry));
            const uint32_t *srcRow = src + sy * vW;
            uint32_t *dstRow = dst + ry * totW;
            NSInteger leftPad = MAX(0, MIN((NSInteger)totW, -reqX0));
            uint32_t firstPx = srcRow[0] | 0xFF000000U;
            for (NSInteger i = 0; i < leftPad; i++)
                dstRow[i] = firstPx;
            NSInteger copyStart = leftPad;
            NSInteger copyEnd = MAX(copyStart, MIN((NSInteger)totW, vW - reqX0));
            NSInteger srcX0 = reqX0 + copyStart;
            for (NSInteger i = copyStart; i < copyEnd; i++)
                dstRow[i] = srcRow[srcX0 + (i - copyStart)] | 0xFF000000U;
            uint32_t lastPx = srcRow[vW - 1] | 0xFF000000U;
            for (NSInteger i = copyEnd; i < (NSInteger)totW; i++)
                dstRow[i] = lastPx;
        }
    } else {
        for (size_t ry = 0; ry < totH; ry++) {
            CGFloat gy = (py0 - padPx + (NSInteger)ry + 0.5) / scale;
            uint32_t *dstRow = dst + ry * totW;
            for (size_t rx = 0; rx < totW; rx++) {
                CGFloat gx = (px0 - padPx + (NSInteger)rx + 0.5) / scale;
                SNOverlay *best = nil;
                CGFloat bestDist = CGFLOAT_MAX;
                for (NSPanel *panel in session.panels) {
                    SNOverlay *v = overlayForPanel(panel);
                    if (v.data.length < 4 || v.pixels.width <= 0 || v.pixels.height <= 0)
                        continue;
                    CGFloat cx = clamp(gx, CGRectGetMinX(v.screen), CGRectGetMaxX(v.screen));
                    CGFloat cy = clamp(gy, CGRectGetMinY(v.screen), CGRectGetMaxY(v.screen));
                    CGFloat d = hypot(gx - cx, gy - cy);
                    if (d < bestDist) {
                        bestDist = d;
                        best = v;
                        if (d == 0.0)
                            break;
                    }
                }
                if (best) {
                    NSInteger sx = (NSInteger)clamp(
                        floor((gx - best.screen.origin.x) * best.pixels.width / best.screen.size.width),
                        0, best.pixels.width - 1);
                    NSInteger sy = (NSInteger)clamp(
                        floor((gy - best.screen.origin.y) * best.pixels.height / best.screen.size.height),
                        0, best.pixels.height - 1);
                    const uint32_t *src = (const uint32_t *)best.data.bytes;
                    dstRow[rx] = src[sy * (NSInteger)best.pixels.width + sx] | 0xFF000000U;
                } else {
                    dstRow[rx] = 0xFF808080U;
                }
            }
        }
    }

    static CIContext *context;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        context = [CIContext contextWithOptions:@{ kCIContextCacheIntermediates : @NO }];
    });
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CIImage *input = [CIImage imageWithBitmapData:padded
                                      bytesPerRow:totW * 4
                                             size:CGSizeMake(totW, totH)
                                           format:kCIFormatBGRA8
                                       colorSpace:space];
    CIImage *blur = [input.imageByClampingToExtent
        imageByApplyingFilter:@"CIGaussianBlur"
          withInputParameters:@{ kCIInputRadiusKey : @(sigmaPx) }];
    if (!context || !blur) {
        CGColorSpaceRelease(space);
        return nil;
    }
    NSMutableData *outPixels = [NSMutableData dataWithLength:w * h * 4];
    [context render:blur
           toBitmap:outPixels.mutableBytes
           rowBytes:w * 4
             bounds:CGRectMake(padPx, padPx, w, h)
             format:kCIFormatBGRA8
         colorSpace:space];
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)outPixels);
    CGImageRef cg = CGImageCreate(w, h, 8, 32, w * 4, space,
                                  (CGBitmapInfo)(kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst),
                                  provider, NULL, false, kCGRenderingIntentDefault);
    CGColorSpaceRelease(space);
    CGDataProviderRelease(provider);
    if (!cg)
        return nil;
    NSImage *image = [[NSImage alloc] initWithCGImage:cg size:drawRect.size];
    CGImageRelease(cg);
    return image;
}

static NSImage *buildRedaction(SNCaptureSession *session, SNAnnotation *ann, CGRect bounds) {
    if (ann.redactStyle == SNRedactFrosted)
        return buildGaussianBlur(session, ann, bounds);

    CGFloat cell = mosaicBlockForStrength(ann.redactStrength);
    NSInteger gx0 = (NSInteger)floor(CGRectGetMinX(bounds) / cell);
    NSInteger gy0 = (NSInteger)floor(CGRectGetMinY(bounds) / cell);
    NSInteger gx1 = (NSInteger)ceil(CGRectGetMaxX(bounds) / cell);
    NSInteger gy1 = (NSInteger)ceil(CGRectGetMaxY(bounds) / cell);
    size_t cols = (size_t)MAX(1, gx1 - gx0);
    size_t rows = (size_t)MAX(1, gy1 - gy0);
    CGRect drawRect = CGRectMake(gx0 * cell, gy0 * cell, cols * cell, rows * cell);

    if (ann.cachedRedaction && CGRectEqualToRect(ann.cachedDrawRect, drawRect) && ann.cachedScale == cell)
        return ann.cachedRedaction;
    ann.cachedDrawRect = drawRect;
    ann.cachedScale = cell;

    if (cols > 16384 || rows > 16384 || cols > 134217728 / rows)
        return nil;

    NSMutableData *grid = [NSMutableData dataWithLength:cols * rows * 4];
    for (size_t y = 0; y < rows; y++) {
        NSInteger gy = gy0 + (NSInteger)y;
        for (size_t x = 0; x < cols; x++) {
            NSInteger gx = gx0 + (NSInteger)x;
            CGRect r = CGRectMake(gx * cell, gy * cell, cell, cell);
            sampleCell(session, r, (uint8_t *)grid.mutableBytes + (y * cols + x) * 4);
        }
    }
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)grid);
    CGImageRef cg = CGImageCreate(cols, rows, 8, 32, cols * 4, space,
                                  (CGBitmapInfo)kCGImageAlphaNoneSkipLast, provider, NULL, false,
                                  kCGRenderingIntentDefault);
    CGColorSpaceRelease(space);
    CGDataProviderRelease(provider);
    if (!cg)
        return nil;
    NSImage *image = [[NSImage alloc] initWithCGImage:cg size:drawRect.size];
    CGImageRelease(cg);
    return image;
}

static NSString *SNResolveSource(NSArray<NSDictionary *> *windows, CGRect rect) {
    if (CGRectIsEmpty(rect) || rect.size.width < 2 || rect.size.height < 2 || !windows.count)
        return nil;
    const int kGrid = 9;
    const int kTotal = kGrid * kGrid;
    NSMutableDictionary<NSString *, NSNumber *> *counts = [NSMutableDictionary dictionary];
    NSMutableArray<NSString *> *order = [NSMutableArray array];
    for (int iy = 0; iy < kGrid; iy++) {
        CGFloat py = rect.origin.y + rect.size.height * ((iy + 0.5) / kGrid);
        for (int ix = 0; ix < kGrid; ix++) {
            CGFloat px = rect.origin.x + rect.size.width * ((ix + 0.5) / kGrid);
            CGPoint pt = CGPointMake(px, py);
            for (NSDictionary *w in windows) {
                if (contains(SNBounds(w[@"rect"]), pt)) {
                    NSString *app = SNValue(w[@"source_app"]);
                    if (app.length) {
                        if (!counts[app])
                            [order addObject:app];
                        counts[app] = @(counts[app].integerValue + 1);
                    }
                    break;
                }
            }
        }
    }
    if (!order.count)
        return nil;
    [order sortUsingComparator:^NSComparisonResult(NSString *a, NSString *b) {
        NSInteger ca = counts[a].integerValue, cb = counts[b].integerValue;
        if (ca != cb)
            return cb > ca ? NSOrderedDescending : NSOrderedAscending;
        return NSOrderedSame;
    }];
    NSString *topApp = order[0];
    double topShare = counts[topApp].doubleValue / kTotal;
    if (topShare < 0.20)
        return nil;
    if (order.count >= 2) {
        NSString *secondApp = order[1];
        double secondShare = counts[secondApp].doubleValue / kTotal;
        if (topShare < 0.65 && secondShare >= 0.25 && topShare < secondShare * 2.0) {
            return [NSString stringWithFormat:@"%@ + %@", topApp, secondApp];
        }
    }
    return topApp;
}

static void drawRedaction(SNAnnotation *ann, SNCaptureSession *session, CGPoint origin) {
    CGRect bounds = redactBounds(ann);
    if (CGRectIsEmpty(bounds))
        return;
    ann.cachedRedaction = buildRedaction(session, ann, bounds);
    [NSGraphicsContext saveGraphicsState];
    [redactClipPath(ann, origin) addClip];
    CGRect dst = CGRectOffset(ann.cachedDrawRect, -origin.x, -origin.y);
    if (ann.cachedRedaction) {
        NSGraphicsContext.currentContext.imageInterpolation =
            ann.redactStyle == SNRedactMosaic ? NSImageInterpolationNone : NSImageInterpolationHigh;
        [ann.cachedRedaction drawInRect:dst fromRect:NSZeroRect operation:NSCompositingOperationSourceOver
                                fraction:1.0 respectFlipped:YES hints:nil];
    } else {
        [solidRedactColor(0) setFill];
        NSRectFill(CGRectOffset(bounds, -origin.x, -origin.y));
    }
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
    [NSGraphicsContext saveGraphicsState];
    CGContextRef cg = NSGraphicsContext.currentContext.CGContext;
    CGContextSetBlendMode(cg, kCGBlendModeNormal);
    CGContextSetAlpha(cg, 1.0);
    NSColor *color = paletteColor(session, ann.colorIndex);
    CGFloat width = strokeWidthFor(ann.sizeIndex);
    switch (ann.kind) {
    case SNToolRect: {
        CGRect r = CGRectStandardize(CGRectMake(ann.start.x - origin.x, ann.start.y - origin.y,
                                                ann.end.x - ann.start.x, ann.end.y - ann.start.y));
        if (!CGRectIsEmpty(r)) {
            [color setStroke];
            NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:r xRadius:2 yRadius:2];
            path.lineWidth = width;
            [path stroke];
        }
        break;
    }
    case SNToolArrow: {
        CGPoint a = CGPointMake(ann.start.x - origin.x, ann.start.y - origin.y);
        CGPoint b = CGPointMake(ann.end.x - origin.x, ann.end.y - origin.y);
        CGFloat len = hypot(b.x - a.x, b.y - a.y);
        if (len >= 2) {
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
        }
        break;
    }
    case SNToolPen: {
        if (ann.points.count == 1) {
            [color setFill];
            CGPoint p = ann.points.firstObject.pointValue;
            CGRect dot = NSMakeRect(p.x - origin.x - width / 2, p.y - origin.y - width / 2, width, width);
            [[NSBezierPath bezierPathWithOvalInRect:dot] fill];
        } else if (ann.points.count > 1) {
            [color setStroke];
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
        }
        break;
    }
    case SNToolMosaic:
        if (ann.redactStyle == SNRedactSolid)
            drawSolidRedact(ann, origin);
        else
            drawRedaction(ann, session, origin);
        break;
    case SNToolText: {
        if (ann.text.length) {
            NSDictionary *attrs = @{
                NSFontAttributeName : [NSFont systemFontOfSize:fontSizeFor(ann.sizeIndex)
                                                        weight:NSFontWeightSemibold],
                NSForegroundColorAttributeName : color
            };
            [ann.text drawAtPoint:CGPointMake(ann.start.x - origin.x, ann.start.y - origin.y)
                   withAttributes:attrs];
        }
        break;
    }
    default:
        break;
    }
    [NSGraphicsContext restoreGraphicsState];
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
    SNRefreshOverlays(self.capture);
}
- (CGPoint)point:(NSEvent *)e {
    CGPoint p = [self.window convertPointToScreen:e.locationInWindow];
    return SNFlip((CGRect){p, CGSizeZero}).origin;
}
- (NSString *)recordDisplay {
    for (NSPanel *panel in self.capture.panels) {
        SNOverlay *view = overlayForPanel(panel);
        if (CGRectContainsRect(view.screen, self.capture.selection))
            return view.displayID;
    }
    return nil;
}
- (NSString *)recordRestriction {
    SNCaptureSession *s = self.capture;
    if (s.annotations.count || s.translated || self.textEditor.stringValue.length)
        return s.english ? @"Remove annotations and translations first" : @"请先清除标注和翻译";
    if (s.selection.size.width < 16 || s.selection.size.height < 16)
        return s.english ? @"Select at least 16 × 16 pt" : @"选区至少为 16 × 16 点";
    if (!self.recordDisplay)
        return s.english ? @"Select an area on one display" : @"请在单个屏幕内选择区域";
    return nil;
}
- (void)enforceRecordRestriction {
    SNCaptureSession *s = self.capture;
    if (s.activeTool == SNToolRecord && self.recordRestriction) {
        s.activeTool = SNToolNone;
        s.notice = self.recordRestriction;
    }
}
- (CGRect)barButtonRect:(NSInteger)index {
    CGFloat gap = kBarGap * ((index >= 5) + (index >= 7) + (index >= 9) + (index >= 13));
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
// For Mosaic tool: [3 styles] | [box/brush] | [strength slider or shades]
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
    if (s.activeTool == SNToolRecord) {
        CGFloat x = self.subBar.origin.x + kBarPad;
        NSArray *tips = en ? @[ @"Record MP4 (up to 3m)", @"Record GIF (15fps · up to 10s)" ]
                           : @[ @"录制 MP4 视频（最长 3 分钟）", @"录制 GIF 动图（15fps · 最长 10 秒）" ];
        for (NSInteger i = 0; i < 2; i++) {
            CGRect cell = CGRectMake(x + i * (58 + kBarGap), self.subBar.origin.y + 3, 58, kSubH - 6);
            if (contains(cell, local)) {
                if (styleOut) *styleOut = i;
                if (tipOut) *tipOut = tips[i];
                if (rectOut) *rectOut = cell;
                return YES;
            }
        }
        return NO;
    }
    if (s.activeTool == SNToolMosaic) {
        CGFloat x = self.subBar.origin.x + kBarPad;
        NSArray *styleTips = en ? @[ @"Mosaic", @"Frosted blur", @"Solid mask" ]
                                : @[ @"马赛克", @"毛玻璃模糊", @"纯色遮盖" ];
        for (NSInteger i = 0; i < 3; i++) {
            CGRect cell = CGRectMake(x + i * kBarCell, self.subBar.origin.y + 3, kBarCell, kSubH - 6);
            if (contains(cell, local)) {
                if (styleOut) *styleOut = i;
                if (tipOut) *tipOut = styleTips[i];
                if (rectOut) *rectOut = cell;
                return YES;
            }
        }
        CGFloat sx = x + 3 * kBarCell + kBarGap;
        NSArray *shapeTips = en ? @[ @"Box redact", @"Brush redact" ]
                                : @[ @"框选打码", @"涂抹打码" ];
        for (NSInteger i = 0; i < 2; i++) {
            CGRect cell = CGRectMake(sx + i * kBarCell, self.subBar.origin.y + 3, kBarCell, kSubH - 6);
            if (contains(cell, local)) {
                if (brushOut) *brushOut = i;
                if (tipOut) *tipOut = shapeTips[i];
                if (rectOut) *rectOut = cell;
                return YES;
            }
        }
        CGFloat dx = sx + 2 * kBarCell + kBarGap;
        if (s.mosaicStyle == SNRedactSolid) {
            NSArray *shadeTips = en ? @[ @"Dark mask", @"Gray mask", @"Light mask" ]
                                    : @[ @"深色遮盖", @"中灰遮盖", @"浅色遮盖" ];
            for (NSInteger i = 0; i < 3; i++) {
                CGRect cell = CGRectMake(dx + i * 22, self.subBar.origin.y, 22, kSubH);
                if (contains(cell, local)) {
                    if (sizeOut) *sizeOut = i;
                    if (tipOut) *tipOut = shadeTips[i];
                    if (rectOut) *rectOut = cell;
                    return YES;
                }
            }
        } else if (!CGRectIsEmpty(self.sliderRect) && contains(NSInsetRect(self.sliderRect, -6, -6), local)) {
            if (tipOut) {
                BOOL frost = s.mosaicStyle == SNRedactFrosted;
                *tipOut = en ? (frost ? @"Blur strength (scroll)" : @"Mosaic size (scroll)")
                             : (frost ? @"毛玻璃强度（滚轮可调）" : @"马赛克粒度（滚轮可调）");
            }
            if (rectOut) *rectOut = self.sliderRect;
            return YES;
        }
        return NO;
    }

    CGFloat x = self.subBar.origin.x + kBarPad;
    NSArray *sizeTips = s.activeTool == SNToolText
        ? (en ? @[ @"Small", @"Medium", @"Large" ] : @[ @"小字", @"中字", @"大字" ])
        : (en ? @[ @"Thin", @"Medium", @"Thick" ] : @[ @"细", @"中", @"粗" ]);
    for (NSInteger i = 0; i < 3; i++) {
        CGRect cell = CGRectMake(x + i * 22, self.subBar.origin.y, 22, kSubH);
        if (contains(cell, local)) {
            if (sizeOut) *sizeOut = i;
            if (tipOut) *tipOut = sizeTips[i];
            if (rectOut) *rectOut = cell;
            return YES;
        }
    }
    CGFloat cx = x + 3 * 22 + kBarGap;
    NSArray *colorTips = en ? @[ @"Accent", @"Cinnabar", @"Celadon", @"Malachite", @"White", @"Indigo" ]
                            : @[ @"主题色", @"朱砂红", @"天青色", @"石绿", @"素白", @"黛蓝" ];
    for (NSInteger i = 0; i < 6; i++) {
        CGRect cell = CGRectMake(cx + i * 22, self.subBar.origin.y, 22, kSubH);
        if (contains(cell, local)) {
            if (colorOut) *colorOut = i;
            if (tipOut) *tipOut = colorTips[i];
            if (rectOut) *rectOut = cell;
            return YES;
        }
    }
    return NO;
}
- (int)hitHandle:(CGPoint)p rect:(CGRect)r {
    if (r.size.width < 12 || r.size.height < 12)
        return -1;
    BOOL compact = (r.size.width < 32 || r.size.height < 32);
    CGFloat hitR = clamp(MIN(r.size.width, r.size.height) * 0.25, 4.0, 8.0);
    for (int i = 0; i < 9; i++) {
        if (i == 4)
            continue;
        if (compact && (i == 1 || i == 3 || i == 5 || i == 7))
            continue;
        CGPoint h = handle(r, i);
        if (fabs(p.x - h.x) <= hitR && fabs(p.y - h.y) <= hitR)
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
        if (s.reader) {
            CGRect selLocal = CGRectOffset(s.selection, -_screen.origin.x, -_screen.origin.y);
            CGRect workLocal = CGRectOffset(_work, -_screen.origin.x, -_screen.origin.y);
            s.reader.avoidRect = self.bar;
            if ([s.reader hitButton:local inRect:selLocal bounds:workLocal] >= 0) {
                [NSCursor.pointingHandCursor set];
                return;
            }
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
            if (s.reader || s.activeTool == SNToolText)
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
        [self.capture.redoStack removeAllObjects];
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
    tf.textColor = paletteColor(self.capture,self.capture.activeColor);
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
- (void)redoAnnotation {
    SNCaptureSession *s = self.capture;
    if (!s.redoStack.count) return;
    [s.annotations addObject:s.redoStack.lastObject];
    [s.redoStack removeLastObject];
    [self refresh];
}
- (void)preview:(BOOL)translate {
    SNCaptureSession *s = self.capture;
    [self commitTextEditor];
    self.readerDragging = NO;
    ++s.previewToken;
    s.notice = nil;
    BOOL stop = translate ? (s.translated || s.translating) : s.reader != nil;
    s.reader = nil;
    s.translated = s.translating = NO;
    if (!stop && translate && s.translations.count) {
        s.translated = YES;
    } else if (!stop) {
        if (!translate) {
            s.activeTool = SNToolNone;
            SNTextSelection *reader = [SNTextSelection new];
            reader.capture = s;
            reader.english = s.english;
            reader.accentColor = s.frameColor;
            __weak SNCaptureSession *weakSession = s;
            reader.onCopied = ^(NSString *text) {
                SNCaptureSession *strong = weakSession;
                if (!strong || !strong.active)
                    return;
                NSString *msg = strong.english
                                    ? [NSString stringWithFormat:@"Copied %lu chars", (unsigned long)text.length]
                                    : [NSString stringWithFormat:@"已复制 %lu 字", (unsigned long)text.length];
                strong.notice = msg;
                SNRefreshOverlays(strong);
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 1100 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                    if (strong.active && [strong.notice isEqualToString:msg]) {
                        strong.notice = nil;
                        SNRefreshOverlays(strong);
                    }
                });
            };
            s.reader = reader;
        }
        s.translating = translate;
        s.notice = translate ? (s.english ? @"Translating…" : @"翻译中…") : (s.english ? @"Recognizing…" : @"识别中…");
        SNEmit(s.ctx,@{@"kind":@"preview", @"token":@(s.previewToken), @"translate":@(translate), @"rect":SNRect(s.selection)});
    }
    [self refresh];
}
- (void)selectTool:(SNTool)tool {
    [self commitTextEditor];
    if (self.capture.reader) [self preview:NO];
    self.capture.activeTool = (self.capture.activeTool == tool) ? SNToolNone : tool;
    [self refresh];
}
- (void)undoAnnotation {
    if (_textEditor) {
        [self cancelTextEditor];
        return;
    }
    if (self.capture.annotations.count) {
        [self.capture.redoStack addObject:self.capture.annotations.lastObject];
        [self.capture.annotations removeLastObject];
        [self refresh];
    }
}
- (void)hover:(NSEvent *)e {
    SNCaptureSession *s = self.capture;
    if (!s.active || self.down || self.readerDragging)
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
    if (s.reader && s.locked) {
        CGRect selLocal = CGRectOffset(s.selection, -_screen.origin.x, -_screen.origin.y);
        CGRect workLocal = CGRectOffset(_work, -_screen.origin.x, -_screen.origin.y);
        s.reader.avoidRect = self.bar;
        if (_hoveredAction >= 0 || subTip.length) {
            [s.reader hover:CGPointMake(-1e6, -1e6) inRect:selLocal bounds:workLocal];
        } else {
            [s.reader hover:local inRect:selLocal bounds:workLocal];
            if (s.reader.hoverButton >= 0) {
                NSArray *items = [s.reader buttons:selLocal bounds:workLocal];
                if (s.reader.hoverButton < (NSInteger)items.count) {
                    NSDictionary *item = items[s.reader.hoverButton];
                    NSString *tip = item[@"tip"];
                    if (tip.length) {
                        subTip = tip;
                        subRect = SNBounds(item[@"box"]);
                    } else if ([item[@"compact"] boolValue]) {
                        NSString *act = item[@"action"];
                        if ([act isEqual:@"select_all"])
                            subTip = s.english ? @"Select all ⌘A" : @"全选 ⌘A";
                        else if ([act isEqual:@"clear"])
                            subTip = s.english ? @"Clear selection" : @"清除选区";
                        else if ([act isEqual:@"copy_all"])
                            subTip = s.english ? @"Copy all text" : @"复制全部文字";
                        else
                            subTip = s.english ? @"Copy text ⌘C" : @"复制文字 ⌘C";
                        subRect = SNBounds(item[@"box"]);
                    }
                }
            }
        }
    }
    _hoveredSubTip = subTip;
    _hoveredSubRect = subRect;
    [self updateCursorForLocal:local global:p];
    NSUInteger revision = ++s.revision;
    if (s.locked) {
        [self refresh];
        return;
    }
    if (e.modifierFlags & NSEventModifierFlagControl) {
        self.parents = nil;
        self.hoverWindow = nil;
        s.source = nil;
        s.selection = CGRectZero;
        [self refresh];
        return;
    }
    CGRect limit = self.screen;
    NSDictionary *hit = nil;
    for (NSDictionary *w in s.windows) {
        CGRect r = SNBounds(w[@"rect"]);
        if (contains(r, p)) {
            limit = r;
            hit = w;
            break;
        }
    }
    NSNumber *windowID = hit[@"window_id"] ?: @0;
    if ([self.hoverWindow isEqual:windowID] && contains(s.selection, p) &&
        CGRectEqualToRect(s.selection, self.parents[self.depth].rectValue) &&
        (!CGRectEqualToRect(s.selection, limit) || contains(self.manualRegion, p))) {
        [self refresh];
        return;
    }
    self.hoverWindow = windowID;
    self.manualRegion = CGRectZero;
    self.depth = 0;
    self.parents = @[ [NSValue valueWithRect:limit] ];
    s.source = SNValue(hit[@"source_app"]);
    s.selection = limit;
    [self refresh];
    pid_t pid = [hit[@"pid"] intValue];
    // A same-process AX hit would see our own overlay, not the frozen pin/window.
    BOOL ax = s.ax && pid && pid != getpid();
    uint64_t ctx = s.ctx;
    if (!s.active || s.revision != revision)
        return;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 70 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
      if (!s.active || s.revision != revision)
          return;
      dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        // revision is atomic; active and all AppKit state stay on the main queue.
        if (s.revision != revision)
            return;
        NSArray *chain = ax ? controls(pid, p, limit) : nil;
        if (s.revision != revision)
            return;
        CGRect edge = chain.count ? CGRectZero : sn_edge(ctx, p, limit);
        dispatch_async(dispatch_get_main_queue(), ^{
          if (!s.active || s.revision != revision || s.locked || self.down)
              return;
          if (chain.count) {
              self.parents = [chain arrayByAddingObjectsFromArray:self.parents];
              s.selection = self.parents.firstObject.rectValue;
          } else if (edge.size.width >= 12 && edge.size.height >= 12 && contains(edge, p) &&
                     CGRectContainsRect(limit, edge) && !CGRectEqualToRect(edge, limit)) {
              // Pixel structure is only a secondary choice inside a real window.
              self.parents = [self.parents arrayByAddingObject:[NSValue valueWithRect:edge]];
              if (pid)
                  return;
              self.depth = 1;
              s.selection = edge;
          } else {
              return;
          }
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
    if (self.capture.locked || self.down || self.parents.count < 2)
        return;
    ++self.capture.revision;
    self.manualRegion = self.capture.selection;
    NSInteger count = (NSInteger)self.parents.count;
    self.depth = (self.depth + delta + count) % count;
    self.capture.selection = self.parents[self.depth].rectValue;
    [self refresh];
}
- (void)adjustStrength:(CGFloat)value {
    SNCaptureSession *s = self.capture;
    s.redactStrength = clamp(value, 0.15, 1.00);
    SNAnnotation *last = _draft ?: s.annotations.lastObject;
    if (last.kind == SNToolMosaic && last.redactStyle == s.mosaicStyle &&
        last.redactStrength != s.redactStrength) {
        last.redactStrength = s.redactStrength;
        last.cachedRedaction = nil;
    }
    _hoveredSubTip = nil; // The slider already displays the percentage.
    [self refresh];
}
- (void)scrollWheel:(NSEvent *)e {
    if (!e.scrollingDeltaY || e.momentumPhase != NSEventPhaseNone)
        return;
    SNCaptureSession *s = self.capture;
    if (s.locked && s.activeTool == SNToolMosaic && s.mosaicStyle != SNRedactSolid) {
        CGFloat step = e.hasPreciseScrollingDeltas ? (e.scrollingDeltaY * 0.0025)
                                                   : (e.scrollingDeltaY > 0 ? 0.05 : -0.05);
        [self adjustStrength:s.redactStrength + step];
        return;
    }
    if (s.locked || self.parents.count < 2)
        return;
    if (e.hasPreciseScrollingDeltas) {
        if (e.phase == NSEventPhaseBegan)
            _wheelDelta = 0;
        _wheelDelta += e.scrollingDeltaY;
        if (fabs(_wheelDelta) < 24)
            return;
        _wheelDelta = 0;
    }
    [self cycleDepth:e.scrollingDeltaY < 0 ? 1 : -1];
}
- (void)cancel {
    self.readerDragging = NO;
    [self cancelTextEditor];
    [self.capture finish:@{@"kind" : @"cancel"}];
}
- (void)reselect {
    SNCaptureSession *s = self.capture;
    self.readerDragging = NO;
    [self cancelTextEditor];
    ++s.revision;
    s.locked = NO;
    s.activeTool = SNToolNone;
    s.selection = CGRectZero;
    s.source = nil;
    [s.annotations removeAllObjects];
    [s.redoStack removeAllObjects];
    _hoverWindow = nil;
    _parents = nil;
    _draft = nil;
    self.down = NO;
    [self refresh];
}
- (void)menuAction:(NSMenuItem *)item {
    switch (item.tag) {
        case 0: [self.capture commit:@"copy"]; break;
        case 1: [self.capture commit:@"pin"]; break;
        case 2: [self preview:YES]; break;
        case 3: [self preview:NO]; break;
        case 4: [self.capture commit:@"save"]; break;
        case 5: [self reselect]; break;
        case 10: [self.capture.reader copySelection:self]; break;
        case 11: [self.capture.reader copyAll:self]; break;
        case 12: [self.capture.reader selectAll:self]; [self refresh]; break;
        case 13: [self preview:NO]; break;
        default: [self cancel]; break;
    }
}
- (void)rightMouseDown:(NSEvent *)e {
    SNCaptureSession *s = self.capture;
    if (!s.locked) { [self cancel]; return; }
    if (!contains(s.selection,[self point:e])) { [self reselect]; return; }
    if (s.reader) {
        NSMenu *menu = [NSMenu new];
        if ([s.reader hasSelection]) {
            NSMenuItem *c = [menu addItemWithTitle:s.english ? @"Copy selected text" : @"复制选中文字"
                                            action:@selector(menuAction:) keyEquivalent:@""];
            c.tag = 10; c.target = self;
        }
        if (s.reader.lines.count) {
            NSMenuItem *all = [menu addItemWithTitle:s.english ? @"Copy all text" : @"复制全部文字"
                                              action:@selector(menuAction:) keyEquivalent:@""];
            all.tag = 11; all.target = self;
            NSMenuItem *sel = [menu addItemWithTitle:s.english ? @"Select all" : @"全选"
                                              action:@selector(menuAction:) keyEquivalent:@""];
            sel.tag = 12; sel.target = self;
            [menu addItem:[NSMenuItem separatorItem]];
        }
        NSMenuItem *exitItem = [menu addItemWithTitle:s.english ? @"Exit text selection" : @"退出划字"
                                               action:@selector(menuAction:) keyEquivalent:@""];
        exitItem.tag = 13; exitItem.target = self;
        [NSMenu popUpContextMenu:menu withEvent:e forView:self];
        return;
    }
    if (_textEditor || s.activeTool != SNToolNone) {
        [self commitTextEditor];
        s.activeTool = SNToolNone;
        [self refresh];
        return;
    }
    BOOL on = s.translated || s.translating;
    NSArray *titles = s.english
        ? @[@"Copy",@"Pin",on ? @"Show original" : @"Translate",@"Select text",@"Save as PNG",@"Reselect",@"Cancel"]
        : @[@"复制",@"贴图",on ? @"取消翻译" : @"翻译",@"划字复制",@"另存为 PNG",@"重选区域",@"取消截图"];
    NSMenu *menu = [NSMenu new];
    for (NSInteger i=0; i<(NSInteger)titles.count; i++) {
        NSMenuItem *item = [menu addItemWithTitle:titles[i] action:@selector(menuAction:) keyEquivalent:@""];
        item.tag = i;
        item.target = self;
    }
    [NSMenu popUpContextMenu:menu withEvent:e forView:self];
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
        self.down = YES;
        self.draggingSlider = YES;
        [self adjustStrength:0.15 + t * 0.85];
        return;
    }

    NSInteger subStyle = -1, subBrush = -1, subSize = -1, subColor = -1;
    if ([self hitSubBar:local styleOut:&subStyle brushOut:&subBrush sizeOut:&subSize colorOut:&subColor
                 tipOut:NULL rectOut:NULL]) {
        if (s.activeTool == SNToolRecord && subStyle >= 0) {
            if (!self.recordRestriction) {
                NSString *fmt = subStyle == 1 ? @"gif" : @"mp4";
                if (s.windows.count)
                    s.source = SNResolveSource(s.windows, s.selection);
                [s finish:@{@"kind":@"record", @"format":fmt, @"rect":SNRect(s.selection),
                            @"display_id":self.recordDisplay, @"source":s.source ?: NSNull.null}];
            }
            return;
        }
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
            _textEditor.textColor = paletteColor(s,s.activeColor);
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
        } else if (action == 6) {
            [self redoAnnotation];
        } else if (action == 7 || action == 8) {
            [self preview:action == 8];
        } else if (action == 12) {
            if (!self.recordRestriction) {
                [self selectTool:SNToolRecord];
            }
        } else if (action == 13) {
            [self cancel];
        } else {
            [s commit:@[ @"copy", @"pin", @"save" ][action - 9]];
        }
        return;
    }

    if (s.reader && s.locked) {
        CGRect selLocal = CGRectOffset(s.selection, -_screen.origin.x, -_screen.origin.y);
        CGRect workLocal = CGRectOffset(_work, -_screen.origin.x, -_screen.origin.y);
        s.reader.avoidRect = self.bar;
        BOOL onButton = [s.reader hitButton:local inRect:selLocal bounds:workLocal] >= 0;
        if (onButton || (contains(s.selection, p) && [self hitHandle:p rect:s.selection] < 0)) {
            BOOL hitBtn = [s.reader press:local
                                   inRect:selLocal
                                   bounds:workLocal
                               clickCount:e.clickCount
                                     view:self];
            self.readerDragging = !hitBtn && s.reader.selecting;
            [self updateCursorForLocal:local global:p];
            [self refresh];
            return;
        }
    }
    if (_textEditor) {
        [self commitTextEditor];
        if (s.activeTool == SNToolText && contains(s.selection, p)) {
            [self startTextAtGlobal:p];
            return;
        }
    }

    // Allow double-click anywhere inside the selection to commit & copy immediately,
    // even while an annotation/redaction tool is active.
    if (e.clickCount == 2 && contains(s.selection, p) &&
        [self hitHandle:p rect:s.selection] < 0) {
        SNAnnotation *last = s.annotations.lastObject;
        BOOL justPointTool = s.activeTool == SNToolPen || (s.activeTool == SNToolMosaic && s.mosaicBrush);
        if (justPointTool && last && last.points.count == 1) {
            [s.annotations removeLastObject];
        }
        [s commit:@"copy"];
        return;
    }

    if (s.locked && s.activeTool != SNToolNone && s.activeTool != SNToolRecord && contains(s.selection, p) &&
        [self hitHandle:p rect:s.selection] < 0) {
        if (s.activeTool == SNToolText) {
            [self startTextAtGlobal:p];
            return;
        }
        SNAnnotation *ann = [SNAnnotation new];
        ann.kind = (SNTool)s.activeTool;
        ann.redactStyle = (SNRedactStyle)s.mosaicStyle;
        ann.redactStrength = s.redactStrength;
        ann.brushRadius = mosaicBrushRadiusForStrength(s.redactStrength);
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
    if (e.modifierFlags & NSEventModifierFlagControl) {
        s.locked = NO;
        s.activeTool = SNToolNone;
        [s.annotations removeAllObjects];
        [s.redoStack removeAllObjects];
        s.selection = CGRectZero;
        s.source = nil;
    }
    self.start = p;
    self.down = YES;
    self.drag = -1;
    _hoveredAction = -1;
    _hoveredSubTip = nil;
    _latch = CGPointMake(NAN, NAN);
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
    if (self.readerDragging && self.capture.reader) {
        CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];
        CGRect selLocal = CGRectOffset(self.capture.selection, -_screen.origin.x, -_screen.origin.y);
        [self.capture.reader drag:local inRect:selLocal];
        [self refresh];
        return;
    }
    if (!self.down)
        return;
    SNCaptureSession *s = self.capture;
    if (self.draggingSlider) {
        CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];
        CGFloat t = clamp((local.x - CGRectGetMinX(self.sliderRect)) / MAX(1.0, self.sliderRect.size.width),
                          0.0, 1.0);
        [self adjustStrength:0.15 + t * 0.85];
        return;
    }
    CGPoint p = [self point:e];
    s.cursor = p;
    if (self.drag == -2 && _draft) {
        CGPoint clamped = CGPointMake(clamp(p.x, CGRectGetMinX(s.selection), CGRectGetMaxX(s.selection)),
                                      clamp(p.y, CGRectGetMinY(s.selection), CGRectGetMaxY(s.selection)));
        _draft.end = clamped;
        if (_draft.points) {
            CGPoint prev = _draft.points.lastObject.pointValue;
            if (hypot(clamped.x - prev.x, clamped.y - prev.y) >= 2.0)
                [_draft.points addObject:[NSValue valueWithPoint:clamped]];
        }
        [self refresh];
        return;
    }
    if (self.drag < 0 && !s.locked && hypot(p.x - self.start.x, p.y - self.start.y) < 3)
        return;
    CGRect r = self.initial;
    BOOL snap = !(e.modifierFlags & NSEventModifierFlagControl);
    if (!snap)
        _latch = CGPointMake(NAN, NAN);
    if (self.drag == 4) {
        CGRect moved = CGRectOffset(r, p.x - self.start.x, p.y - self.start.y);
        if (snap)
            moved.origin = sn_snap(s.ctx, moved, &_latch);
        s.selection = [self clampedRect:moved];
        [self enforceRecordRestriction];
    } else {
        CGPoint a = self.drag < 0 ? self.start : handle(r, 8 - self.drag);
        if (snap) {
            if (self.drag < 0) {
                CGPoint initialLatch = CGPointMake(NAN, NAN);
                a = sn_snap(s.ctx, (CGRect){a, CGSizeZero}, &initialLatch);
            }
            p = sn_snap(s.ctx, (CGRect){p, CGSizeZero}, &_latch);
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
    s.source = nil;
    s.locked = YES;
    [self refresh];
}
- (void)mouseUp:(NSEvent *)e {
    if (self.readerDragging) {
        self.readerDragging = NO;
        if (self.capture.reader) {
            [self.capture.reader releaseDrag];
            CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];
            CGRect selLocal = CGRectOffset(self.capture.selection, -_screen.origin.x, -_screen.origin.y);
            CGRect workLocal = CGRectOffset(_work, -_screen.origin.x, -_screen.origin.y);
            self.capture.reader.avoidRect = self.bar;
            [self.capture.reader hover:local inRect:selLocal bounds:workLocal];
        }
        [self updateCursorForLocal:[self convertPoint:e.locationInWindow fromView:nil]
                            global:[self point:e]];
        [self refresh];
        return;
    }
    if (!self.down)
        return;
    self.down = NO;
    if (self.draggingSlider) {
        self.draggingSlider = NO;
        [self refresh];
        return;
    }
    if (self.drag == -2 && _draft) {
        [self finishDraft];
        self.drag = -1;
        [self refresh];
        return;
    }
    self.capture.locked = !CGRectIsEmpty(self.capture.selection);
    if (self.capture.locked && self.capture.windows.count)
        self.capture.source = SNResolveSource(self.capture.windows, self.capture.selection);
    CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];
    _hoveredAction = [self hitAction:local];
    [self updateCursorForLocal:local global:[self point:e]];
    [self refresh];
}
- (void)finishDraft {
    if (!_draft)
        return;
    BOOL valid = _draft.points ? _draft.points.count > 0
                               : hypot(_draft.end.x - _draft.start.x, _draft.end.y - _draft.start.y) >= 3.0;
    if (_draft.kind == SNToolMosaic && _draft.mosaicRect)
        valid = !CGRectIsEmpty(redactBounds(_draft));
    if (valid) {
        [self.capture.redoStack removeAllObjects];
        [self.capture.annotations addObject:_draft];
    }
    _draft = nil;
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
    if (s.reader && cmd && [k isEqual:@"a"]) {
        [s.reader selectAll:self];
        [self refresh];
    } else if (s.reader && cmd && [k isEqual:@"c"]) {
        if ([s.reader hasSelection])
            [s.reader copySelection:self];
        else
            [s.reader copyAll:self];
    } else if (s.reader && (e.keyCode == 36 || e.keyCode == 76)) {
        if ([s.reader hasSelection])
            [s.reader copySelection:self];
        else if (s.reader.lines.count)
            [s.reader copyAll:self];
        else
            [s commit:@"copy"];
    } else if (e.keyCode == 53) {
        if (s.reader) {
            if ([s.reader hasSelection]) {
                [s.reader clearSelection:self];
                [self refresh];
            } else {
                [self preview:NO];
            }
        } else if (_textEditor) {
            [self cancelTextEditor];
        } else if (s.activeTool != SNToolNone) {
            s.activeTool = SNToolNone;
            [self refresh];
        } else {
            [self cancel];
        }
    } else if (cmd && ([k isEqual:@"y"] || (shift && [k isEqual:@"z"]))) {
        [self redoAnnotation];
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
            SNOverlay *v = overlayForPanel(panel);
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
        if (!CGRectIsEmpty(r)) {
            s.selection = r;
            s.source = SNResolveSource(s.windows, s.selection);
            [self enforceRecordRestriction];
        }
        [self refresh];
    }
}
- (BOOL)performKeyEquivalent:(NSEvent *)e {
    if (e.modifierFlags & NSEventModifierFlagCommand) {
        NSString *k = e.charactersIgnoringModifiers.lowercaseString;
        if ([k isEqual:@"s"] || (self.capture.reader && ([k isEqual:@"c"] || [k isEqual:@"a"])) ||
            (([k isEqual:@"z"] || [k isEqual:@"y"]) && !_textEditor)) {
            [self keyDown:e];
            return YES;
        }
    }
    return [super performKeyEquivalent:e];
}
- (NSString *)tooltipForAction:(NSInteger)index {
    SNCaptureSession *s = self.capture;
    NSString *pinKey = s.pinShortcut.length ? s.pinShortcut : @"F3";
    BOOL reading = s.reader != nil;
    BOOL transOn = s.translated || s.translating;
    if (s.english) {
        NSArray *tips = @[
            @"Rect 1", @"Arrow 2", @"Pen 3", @"Redact 4", @"Text 5", @"Undo ⌘Z",
            @"Redo ⇧⌘Z", reading ? @"Exit text selection" : @"Select text",
            transOn ? @"Show original" : @"Translate", @"Copy ↵",
            [NSString stringWithFormat:@"Pin %@", pinKey], @"Save ⌘S", self.recordRestriction ?: @"Record", @"Cancel Esc"
        ];
        return index >= 0 && index < kBarCount ? tips[index] : nil;
    }
    NSArray *tips = @[
        @"矩形 1", @"箭头 2", @"画笔 3", @"打码 4", @"文字 5", @"撤销 ⌘Z",
        @"重做 ⇧⌘Z", reading ? @"关闭划字" : @"划字复制",
        transOn ? @"取消翻译" : @"翻译", @"复制 ↵",
        [NSString stringWithFormat:@"贴图 %@", pinKey], @"保存 ⌘S", self.recordRestriction ?: @"录屏 / GIF", @"取消 Esc"
    ];
    return index >= 0 && index < kBarCount ? tips[index] : nil;
}

- (void)drawRect:(NSRect)dirty {
    SNCaptureSession *s = self.capture;
    CGRect r = CGRectOffset(s.selection, -_screen.origin.x, -_screen.origin.y);
    if (_background) {
        NSRectFillUsingOperation(dirty, NSCompositingOperationClear);
    } else {
        // Standalone/offscreen rendering has no composited background.
        [_image drawInRect:self.bounds
              fromRect:NSZeroRect
             operation:NSCompositingOperationCopy
              fraction:1
        respectFlipped:YES
                 hints:nil];
    }

    if (s.translated) SNDrawTranslations(s.translations,r);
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
    [[NSColor colorWithWhite:0 alpha:.32] setFill];
    [mask fill];
    self.bar = CGRectZero;
    self.subBar = CGRectZero;
    self.sliderRect = CGRectZero;

    if (!CGRectIsEmpty(r) && CGRectIntersectsRect(self.bounds, r)) {
        NSColor *accent = s.frameColor ?: SNColorFromHex(@"#C7A96B");
        CGFloat line = MAX(1.0, 1.5 / self.window.backingScaleFactor);
        [accent setFill];
        NSFrameRectWithWidth(r, line);
        if (r.size.width >= 12 && r.size.height >= 12) {
            BOOL compact = (r.size.width < 32 || r.size.height < 32);
            CGFloat hSz = compact ? 5.0 : 7.0;
            for (int i = 0; i < 9; i++) {
                if (i == 4)
                    continue;
                if (compact && (i == 1 || i == 3 || i == 5 || i == 7))
                    continue;
                CGPoint p = handle(r, i);
                CGRect hRect = NSMakeRect(round(p.x - hSz / 2), round(p.y - hSz / 2), hSz, hSz);
                NSBezierPath *dot = [NSBezierPath bezierPathWithRoundedRect:hRect xRadius:1.5 yRadius:1.5];
                [NSColor.whiteColor setFill];
                [dot fill];
                [accent setStroke];
                dot.lineWidth = 1;
                [dot stroke];
            }
        }
        NSRect work = CGRectOffset(_work, -_screen.origin.x, -_screen.origin.y);

        BOOL placedBelow = YES;
        if (s.locked && (!self.down || self.draggingSlider)) {
            CGFloat extraH = s.activeTool != SNToolNone ? (kSubH + 6) : 0;
            CGFloat y = NSMaxY(r) + 10;
            if (y + kBarH + extraH > NSMaxY(work)) {
                y = NSMinY(r) - kBarH - 10;
                placedBelow = NO;
            }
            self.bar = CGRectMake(clamp(NSMaxX(r) - kBarW, NSMinX(work), NSMaxX(work) - kBarW),
                                  clamp(y, NSMinY(work), NSMaxY(work) - kBarH), kBarW, kBarH);
        }
        if (s.reader) {
            s.reader.avoidRect = self.bar;
            [s.reader draw:r bounds:work];
        }
        if (!CGRectIsEmpty(self.bar)) {
            CGFloat extraH = s.activeTool != SNToolNone ? (kSubH + 6) : 0;
            plate(self.bar, 8);

            // Hairline dividers between annotations, actions, and cancel.
            [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
            for (NSNumber *index in @[@5,@7,@9,@13]) {
                CGFloat x = NSMinX([self barButtonRect:index.integerValue]) - kBarGap / 2;
                NSRectFill(NSMakeRect(round(x), self.bar.origin.y + 8, 1, kBarH - 16));
            }
            if (s.notice.length) {
                NSDictionary *attrs = pillAttrs(NO,11,NSColor.whiteColor);
                CGFloat w = ceil([s.notice sizeWithAttributes:attrs].width)+16;
                CGRect box = CGRectMake(NSMidX(self.bar)-w/2, placedBelow ? NSMaxY(self.bar)+4+extraH : NSMinY(self.bar)-26-extraH,w,22);
                box.origin.y = clamp(box.origin.y, NSMinY(work), NSMaxY(work)-22);
                plate(box, 5);
                drawText(s.notice,box,attrs);
            }
            NSArray<NSString *> *symbols = @[
                @"rectangle",
                @"arrow.up.right",
                @"pencil",
                @"checkerboard.rectangle",
                @"textformat",
                @"arrow.uturn.backward", @"arrow.uturn.forward",
                @"text.viewfinder", @"translate",
                @"doc.on.doc",
                @"pin",
                @"square.and.arrow.down",
                @"record.circle",
                @"xmark",
            ];
            for (NSInteger i = 0; i < kBarCount; i++) {
                CGRect btn = [self barButtonRect:i];
                BOOL activeTool = (i <= 4 && s.activeTool == i + 1) || (i == 7 && s.reader) || (i == 8 && (s.translated || s.translating)) || (i == 12 && s.activeTool == SNToolRecord);
                BOOL disabled = (i == 5 && s.annotations.count == 0 && !_textEditor) || (i == 6 && !s.redoStack.count) ||
                                (i == 12 && self.recordRestriction);
                if (activeTool) {
                    [accent setFill];
                    [[NSBezierPath bezierPathWithRoundedRect:btn xRadius:5 yRadius:5] fill];
                } else if (_hoveredAction == i && !disabled) {
                    NSColor *hi = i == 13 ? [NSColor colorWithSRGBRed:0.86 green:0.26 blue:0.26 alpha:0.32]
                                          : [NSColor colorWithWhite:1.0 alpha:0.15];
                    [hi setFill];
                    [[NSBezierPath bezierPathWithRoundedRect:btn xRadius:5 yRadius:5] fill];
                }
                NSColor *tint = disabled ? [NSColor colorWithWhite:1.0 alpha:0.32]
                                         : (i == 13 && _hoveredAction == i
                                                ? [NSColor colorWithSRGBRed:1.0 green:0.60 blue:0.60 alpha:1.0]
                                                : NSColor.whiteColor);
                if (activeTool && accent.brightnessComponent > 0.65) tint = NSColor.blackColor;
                drawSymbolTinted(symbols[i], btn, 13.0, tint);
            }

            if (s.activeTool != SNToolNone) {
                CGFloat subY = placedBelow ? NSMaxY(self.bar) + 6 : NSMinY(self.bar) - kSubH - 6;
                subY = clamp(subY, NSMinY(work), NSMaxY(work) - kSubH);

                if (s.activeTool == SNToolRecord) {
                    CGFloat subW = kBarPad * 2 + 58 * 2 + kBarGap;
                    CGFloat subX = clamp(NSMaxX(self.bar) - subW, NSMinX(work), NSMaxX(work) - subW);
                    self.subBar = CGRectMake(subX, subY, subW, kSubH);
                    plate(self.subBar, 8);
                    CGFloat x = subX + kBarPad;
                    NSArray<NSString *> *labels = @[ @"MP4", @"GIF" ];
                    for (NSInteger i = 0; i < 2; i++) {
                        CGRect cell = CGRectMake(x + i * (58 + kBarGap), subY + 3, 58, kSubH - 6);
                        BOOL hover = !CGRectIsEmpty(_hoveredSubRect) && CGRectEqualToRect(_hoveredSubRect, cell);
                        if (hover) {
                            [accent setFill];
                            [[NSBezierPath bezierPathWithRoundedRect:cell xRadius:5 yRadius:5] fill];
                        }
                        NSColor *fg = (hover && accent.brightnessComponent > 0.65) ? NSColor.blackColor : NSColor.whiteColor;
                        NSColor *dot = (i == 0) ? NSColor.systemRedColor : accent;
                        if (hover) dot = fg;
                        [dot setFill];
                        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cell.origin.x + 8, subY + 13.5, 6, 6)] fill];
                        drawText(labels[i], CGRectMake(cell.origin.x + 14, cell.origin.y, cell.size.width - 14, cell.size.height),
                                 pillAttrs(YES, 11.5, fg));
                    }
                    [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
                    NSRectFill(NSMakeRect(round(x + 58 + kBarGap / 2), subY + 7, 1, kSubH - 14));
                } else if (s.activeTool == SNToolMosaic) {
                    NSString *pct = [NSString stringWithFormat:@"%ld%%", (long)lround(s.redactStrength * 100.0)];
                    NSDictionary *pctAttrs = pillAttrs(YES, 10.5, [NSColor colorWithWhite:1.0 alpha:0.86]);
                    // Fixed width sized for "100%" so the readout never truncates to "3..." or jitters while dragging.
                    CGFloat pctW = MAX(38.0, ceil([@"100%" sizeWithAttributes:pctAttrs].width) + 8.0);
                    CGFloat trackW = 64.0;
                    CGFloat rightW = (s.mosaicStyle == SNRedactSolid) ? (3 * 22.0) : (6.0 + trackW + 6.0 + pctW);
                    CGFloat subW = kBarPad * 2 + 3 * kBarCell + kBarGap + 2 * kBarCell + kBarGap + rightW;
                    CGFloat subX = clamp(NSMinX(self.bar), NSMinX(work), NSMaxX(work) - subW);
                    self.subBar = CGRectMake(subX, subY, subW, kSubH);
                    plate(self.subBar, 8);

                    // 3 redaction styles: Mosaic / Frosted blur / Solid mask
                    CGFloat x = subX + kBarPad;
                    NSArray<NSString *> *styleIcons = @[
                        @"checkerboard.rectangle", @"aqi.medium", @"square.fill"
                    ];
                    for (NSInteger i = 0; i < 3; i++) {
                        CGRect cell = CGRectMake(x + i * kBarCell, subY + 3, kBarCell, kSubH - 6);
                        if (s.mosaicStyle == i) {
                            [accent setFill];
                            [[NSBezierPath bezierPathWithRoundedRect:cell xRadius:5 yRadius:5] fill];
                        }
                        CGFloat pt = (i == 2) ? 11.0 : 13.0;
                        drawSymbolTinted(styleIcons[i], cell, pt,
                                         s.mosaicStyle == i && accent.brightnessComponent > 0.65 ? NSColor.blackColor
                                                                                                 : NSColor.whiteColor);
                    }
                    // Divider
                    [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
                    NSRectFill(NSMakeRect(round(x + 3 * kBarCell + kBarGap / 2), subY + 6, 1, kSubH - 12));

                    // 2 shapes: Box (default) / Brush
                    CGFloat sx = x + 3 * kBarCell + kBarGap;
                    NSArray<NSString *> *shapeIcons = @[ @"rectangle.dashed", @"paintbrush.pointed" ];
                    for (NSInteger i = 0; i < 2; i++) {
                        CGRect cell = CGRectMake(sx + i * kBarCell, subY + 3, kBarCell, kSubH - 6);
                        BOOL selected = (i == 0 && !s.mosaicBrush) || (i == 1 && s.mosaicBrush);
                        if (selected) {
                            [accent setFill];
                            [[NSBezierPath bezierPathWithRoundedRect:cell xRadius:5 yRadius:5] fill];
                        }
                        drawSymbolTinted(shapeIcons[i], cell, 13.0,
                                         selected && accent.brightnessComponent > 0.65 ? NSColor.blackColor
                                                                                       : NSColor.whiteColor);
                    }
                    // Divider
                    [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
                    NSRectFill(NSMakeRect(round(sx + 2 * kBarCell + kBarGap / 2), subY + 6, 1, kSubH - 12));

                    CGFloat dx = sx + 2 * kBarCell + kBarGap;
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
                        // Continuous blur/mosaic strength slider [15%..100%] + tight numeric readout.
                        CGFloat cy = subY + kSubH / 2.0;
                        CGFloat tx = dx + 6.0;
                        self.sliderRect = CGRectMake(tx, cy - 6, trackW, 12);
                        CGRect track = CGRectMake(tx, cy - 1.5, trackW, 3);
                        [[NSColor colorWithWhite:1.0 alpha:0.22] setFill];
                        [[NSBezierPath bezierPathWithRoundedRect:track xRadius:1.5 yRadius:1.5] fill];
                        CGFloat norm = strengthFraction(s.redactStrength);
                        CGRect fill = CGRectMake(tx, cy - 1.5, trackW * norm, 3);
                        [accent setFill];
                        [[NSBezierPath bezierPathWithRoundedRect:fill xRadius:1.5 yRadius:1.5] fill];
                        CGFloat kx = tx + trackW * norm;
                        [NSColor.whiteColor setFill];
                        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(kx - 5, cy - 5, 10, 10)] fill];
                        CGSize pctSz = [pct sizeWithAttributes:pctAttrs];
                        [pct drawInRect:NSMakeRect(tx + trackW + 6.0, subY + (kSubH - pctSz.height) / 2.0,
                                                   pctW, pctSz.height + 2.0)
                            withAttributes:pctAttrs];
                    }
                } else {
                    CGFloat subW = kBarPad * 2 + 3 * 22 + kBarGap + 6 * 22;
                    CGFloat subX = clamp(NSMinX(self.bar), NSMinX(work), NSMaxX(work) - subW);
                    self.subBar = CGRectMake(subX, subY, subW, kSubH);
                    plate(self.subBar, 8);

                    CGFloat x = subX + kBarPad;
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
                    NSRectFill(NSMakeRect(round(x + 3 * 22 + kBarGap / 2), subY + 6, 1, kSubH - 12));
                    CGFloat cx0 = x + 3 * 22 + kBarGap;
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
                        [paletteColor(s,i) setFill];
                        NSBezierPath *dot =
                            [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx - 5.5, cy - 5.5, 11, 11)];
                        [dot fill];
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

        // Dimension pill placed with collision avoidance against toolbar/subBar and selection.
        NSString *title =
            [NSString stringWithFormat:@"%.0f × %.0f%@", r.size.width * _pixels.width / _screen.size.width,
                                       r.size.height * _pixels.height / _screen.size.height,
                                       s.source ? [@" · " stringByAppendingString:s.source] : @""];
        NSDictionary *dimAttrs = pillAttrs(YES, 11.5, NSColor.whiteColor);
        CGFloat pillW = clamp(ceil([title sizeWithAttributes:dimAttrs].width) + 20, 88, 280);
        CGFloat pillX = clamp(NSMinX(r), NSMinX(work), NSMaxX(work) - pillW);
        CGFloat pillY = NSMinY(r) - 30;
        CGRect uiGroup = CGRectIsEmpty(self.bar)
                             ? CGRectZero
                             : (CGRectIsEmpty(self.subBar) ? self.bar : CGRectUnion(self.bar, self.subBar));
        CGRect pill = CGRectMake(pillX, clamp(pillY, NSMinY(work), NSMaxY(work) - 24), pillW, 24);
        if (!CGRectIsEmpty(uiGroup) && CGRectIntersectsRect(NSInsetRect(pill, -2, -2), uiGroup)) {
            if (!placedBelow) {
                CGFloat aboveUi = NSMinY(uiGroup) - 30;
                if (aboveUi >= NSMinY(work))
                    pill.origin.y = aboveUi;
                else if (NSMaxY(r) + 34 <= NSMaxY(work))
                    pill.origin.y = NSMaxY(r) + 10;
            }
        }
        plate(pill, 6);
        drawText(title, pill, dimAttrs);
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

void SNReleaseOverlay(NSPanel *panel) {
    SNOverlay *view = overlayForPanel(panel);
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    view.background.contents = nil;
    [view.background removeFromSuperlayer];
    [CATransaction commit];
    view.background = nil;
    view.draft = nil;
    view.image = nil;
    view.data = nil;
    panel.contentView = nil;
}

BOOL SNPrepareCommit(SNCaptureSession *self) {
    for (NSPanel *p in self.panels) {
        SNOverlay *v = overlayForPanel(p);
        [v commitTextEditor];
        [v finishDraft];
    }
    if (!CGRectIsEmpty(self.selection) && self.windows.count) {
        self.source = SNResolveSource(self.windows, self.selection);
    }
    if (!self.annotations.count && !self.translated)
        return YES;
    if (CGRectIsEmpty(self.selection))
        return NO;
    CGRect sel = self.selection;
    CGFloat maxScaleX = 1.0, maxScaleY = 1.0;
    for (NSPanel *p in self.panels) {
        SNOverlay *v = overlayForPanel(p);
        if (CGRectIntersectsRect(v.screen, sel) && v.screen.size.width > 0 && v.screen.size.height > 0) {
            maxScaleX = MAX(maxScaleX, v.pixels.width / v.screen.size.width);
            maxScaleY = MAX(maxScaleY, v.pixels.height / v.screen.size.height);
        }
    }
    uint32_t outW = (uint32_t)MAX(1, lround(sel.size.width * maxScaleX));
    uint32_t outH = (uint32_t)MAX(1, lround(sel.size.height * maxScaleY));
    if ((uint64_t)outW * (uint64_t)outH > 134217728ULL)
        return NO;
    NSMutableData *buf = [NSMutableData dataWithLength:(size_t)outW * (size_t)outH * 4];
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef cg = CGBitmapContextCreate(buf.mutableBytes, outW, outH, 8, (size_t)outW * 4, space,
                                            kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
    CGColorSpaceRelease(space);
    if (!cg)
        return NO;

    CGContextTranslateCTM(cg, 0, outH);
    CGContextScaleCTM(cg, (CGFloat)outW / sel.size.width, -(CGFloat)outH / sel.size.height);

    NSGraphicsContext *prev = NSGraphicsContext.currentContext;
    NSGraphicsContext *ctx = [NSGraphicsContext graphicsContextWithCGContext:cg flipped:YES];
    NSGraphicsContext.currentContext = ctx;
    for (NSPanel *p in self.panels) {
        SNOverlay *v = overlayForPanel(p);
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
    if (self.translated)
        SNDrawTranslations(self.translations, (CGRect){CGPointZero,sel.size});
    for (SNAnnotation *ann in self.annotations)
        drawAnnotation(ann, self, sel.origin);
    [ctx flushGraphics];
    NSGraphicsContext.currentContext = prev;
    CGContextRelease(cg);

    uint8_t *bytes = (uint8_t *)buf.mutableBytes;
    for (size_t i = 3; i < buf.length; i += 4)
        bytes[i] = 255;
    return sn_annotated(self.ctx, bytes, outW, outH);
}

void SNPresent(SNCaptureSession *self, NSDictionary<NSNumber *, NSData *> *frames,
               NSDictionary<NSNumber *, id> *images) {
    SNOverlay *focus = nil;
    CGPoint cursor = SNFlip((CGRect){NSEvent.mouseLocation, CGSizeZero}).origin;
    for (NSScreen *screen in NSScreen.screens) {
        NSNumber *key = screen.deviceDescription[@"NSScreenNumber"];
        NSData *data = frames[key];
        if (!data)
            continue;
        CGImageRef cg = (__bridge CGImageRef)images[key];
        CGSize size = CGSizeMake(CGImageGetWidth(cg), CGImageGetHeight(cg));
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
        view.displayID = key.stringValue;
        view.screen = SNFlip(screen.frame);
        view.work = SNFlip(screen.visibleFrame);
        view.data = data;
        view.pixels = size;
        view.image = [[NSImage alloc] initWithCGImage:cg size:screen.frame.size];
        NSView *host = panel.contentView;
        host.wantsLayer = YES;
        CALayer *background = [CALayer layer];
        background.frame = host.bounds;
        background.opaque = YES;
        background.contentsGravity = kCAGravityResize;
        background.contentsScale = size.width / screen.frame.size.width;
        background.contents = (__bridge id)cg;
        [host.layer addSublayer:background];
        view.background = background;
        view.wantsLayer = YES;
        [host addSubview:view];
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
