#import "SanceNative.h"

static void drawSymbolTintedPin(NSString *name, CGRect box, CGFloat pt, NSColor *tint) {
    NSImage *base = SNSymbol(name, pt, NSFontWeightMedium);
    if (!base && [name isEqual:@"translate"])
        base = SNSymbol(@"globe", pt, NSFontWeightMedium);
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

static NSScreen *screenForRect(CGRect r) {
    NSScreen *best = NSScreen.mainScreen ?: NSScreen.screens.firstObject;
    CGFloat bestArea = -1;
    for (NSScreen *s in NSScreen.screens) {
        CGRect inter = NSIntersectionRect(r, s.frame);
        CGFloat area = inter.size.width * inter.size.height;
        if (area > bestArea) {
            bestArea = area;
            best = s;
        }
    }
    return best;
}

@class SNPinView;

// External floating toolbar panel positioned outside the pin window so even tiny pins are never covered.
@interface SNPinToolbarView : NSView <NSDraggingSource>
@property(weak) SNPinView *pinView;
@property NSInteger hoveredBtn;
@property BOOL grip;
@property(strong) NSTrackingArea *tracking;
@end

// External non-interactive HUD pill for zoom / opacity readouts (never clips on tiny pins).
@interface SNPinHudView : NSView
@property(copy) NSString *text;
@end

@implementation SNPinHudView
- (BOOL)isFlipped {
    return YES;
}
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    if (!_text.length)
        return;
    CGRect r = self.bounds;
    NSBezierPath *pill = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(r, 0.5, 0.5)
                                                         xRadius:6
                                                         yRadius:6];
    [[NSColor colorWithWhite:0.09 alpha:0.92] setFill];
    [pill fill];
    [[NSColor colorWithWhite:1.0 alpha:0.16] setStroke];
    pill.lineWidth = 1;
    [pill stroke];
    NSDictionary *attrs = @{
        NSFontAttributeName : [NSFont monospacedSystemFontOfSize:11.5 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName : NSColor.whiteColor
    };
    CGSize sz = [_text sizeWithAttributes:attrs];
    [_text drawAtPoint:NSMakePoint(round((NSWidth(r) - sz.width) / 2), round((NSHeight(r) - sz.height) / 2))
        withAttributes:attrs];
}
@end

@interface SNPinView : NSView <NSDraggingSource>
@property uint64_t ctx, generation;
@property(strong) NSImage *image;
@property(copy) NSString *text;
@property(copy) NSArray *color;
@property(copy) NSArray<NSDictionary *> *overlayBlocks;
@property BOOL saved, english, hoverPin, hoverBar, exporting, copiedFlash, overlayActive, overlayLoading;
@property(strong) NSTimer *hudTimer, *hideBarTimer, *flashTimer;
@property(strong) SNKeyPanel *toolbarPanel;
@property(strong) SNPinToolbarView *toolbarView;
@property(strong) SNKeyPanel *hudPanel;
@property(strong) SNPinHudView *hudView;
@property CGSize base;
@property CGFloat zoom;
@property CGPoint start, origin;
@property(strong) NSTrackingArea *tracking;
@property(strong) NSMutableDictionary *transform;
- (void)emit:(NSString *)kind value:(id)value;
- (void)flashCopy;
- (void)copyCurrentToPasteboard;
- (void)more:(NSEvent *)e fromView:(NSView *)v;
- (void)dragOut:(NSEvent *)e fromView:(NSView *)sourceView;
- (void)showHud:(NSString *)text;
- (void)showToolbar;
- (void)scheduleHideToolbar;
- (void)hideToolbarNow;
- (void)cleanupAuxPanels;
@end

static const CGFloat kPinBarW = 180.0;
static const CGFloat kPinBarH = 28.0;

@implementation SNPinToolbarView
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self)
        _hoveredBtn = -1;
    return self;
}
- (BOOL)isFlipped {
    return YES;
}
- (BOOL)acceptsFirstMouse:(NSEvent *)e {
    (void)e;
    return YES;
}
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking)
        [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc]
        initWithRect:NSZeroRect
             options:NSTrackingMouseEnteredAndExited | NSTrackingMouseMoved |
                     NSTrackingActiveAlways | NSTrackingInVisibleRect
               owner:self
            userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (CGRect)buttonRect:(NSInteger)index {
    CGFloat cell = (NSWidth(self.bounds) - 8.0) / 6.0;
    return NSMakeRect(4.0 + index * cell, 3.0, cell, NSHeight(self.bounds) - 6.0);
}
- (NSInteger)hitButton:(CGPoint)p {
    for (NSInteger i = 0; i < 6; i++) {
        if (NSPointInRect(p, [self buttonRect:i]))
            return i;
    }
    return -1;
}
- (void)mouseEntered:(NSEvent *)e {
    (void)e;
    _pinView.hoverBar = YES;
    [_pinView showToolbar];
}
- (void)mouseExited:(NSEvent *)e {
    (void)e;
    _pinView.hoverBar = NO;
    _hoveredBtn = -1;
    self.needsDisplay = YES;
    [_pinView scheduleHideToolbar];
}
- (void)mouseMoved:(NSEvent *)e {
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    NSInteger idx = [self hitButton:p];
    if (idx != _hoveredBtn) {
        _hoveredBtn = idx;
        self.needsDisplay = YES;
    }
    if (idx == 0)
        [NSCursor.openHandCursor set];
    else if (idx > 0)
        [NSCursor.pointingHandCursor set];
    else
        [NSCursor.arrowCursor set];
}
- (void)mouseDown:(NSEvent *)e {
    SNPinView *pin = _pinView;
    if (!pin)
        return;
    [pin.window makeKeyAndOrderFront:nil];
    [pin.window makeFirstResponder:pin];
    _grip = NO;
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    NSInteger btn = [self hitButton:p];
    if (btn < 0)
        return;
    switch (btn) {
    case 0:
        _grip = YES;
        break;
    case 1:
        pin.saved = !pin.saved;
        self.needsDisplay = YES;
        [pin emit:@"keep" value:@(pin.saved)];
        break;
    case 2:
        [pin emit:@"ocr" value:nil];
        break;
    case 3:
        [pin emit:@"translate" value:nil];
        break;
    case 4:
        [pin flashCopy];
        if (pin.overlayActive && pin.overlayBlocks.count)
            [pin copyCurrentToPasteboard];
        else
            [pin emit:@"copy" value:nil];
        break;
    default:
        [pin more:e fromView:self];
        break;
    }
}
- (void)mouseDragged:(NSEvent *)e {
    if (_grip && _pinView) {
        _grip = NO;
        [_pinView dragOut:e fromView:self];
    }
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    (void)session;
    (void)context;
    return NSDragOperationCopy;
}
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    SNPinView *pin = _pinView;
    CGRect bar = self.bounds;
    NSBezierPath *bg = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(bar, 0.5, 0.5)
                                                       xRadius:7
                                                       yRadius:7];
    [[NSColor colorWithWhite:0.09 alpha:0.94] setFill];
    [bg fill];
    [[NSColor colorWithWhite:1.0 alpha:0.16] setStroke];
    bg.lineWidth = 1;
    [bg stroke];

    NSArray<NSString *> *icons = @[
        @"circle.grid.2x3.fill",
        pin.saved ? @"bookmark.fill" : @"bookmark",
        @"text.viewfinder",
        @"translate",
        pin.copiedFlash ? @"checkmark" : @"doc.on.doc",
        @"ellipsis",
    ];
    for (NSInteger i = 0; i < 6; i++) {
        CGRect btn = [self buttonRect:i];
        if (_hoveredBtn == i) {
            [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
            [[NSBezierPath bezierPathWithRoundedRect:btn xRadius:5 yRadius:5] fill];
        }
        NSColor *tint =
            (i == 1 && pin.saved) || (i == 3 && (pin.overlayActive || pin.overlayLoading)) ||
                    (i == 4 && pin.copiedFlash)
                ? NSColor.controlAccentColor
                : [NSColor colorWithWhite:1.0 alpha:0.94];
        drawSymbolTintedPin(icons[i], btn, 12.5, tint);
    }
}
@end

@implementation SNPinView
- (void)dealloc {
    [_hudTimer invalidate];
    [_hideBarTimer invalidate];
    [_flashTimer invalidate];
}
- (BOOL)isFlipped {
    return YES;
}
- (BOOL)acceptsFirstResponder {
    return YES;
}
- (BOOL)acceptsFirstMouse:(NSEvent *)e {
    (void)e;
    return YES;
}
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking)
        [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc]
        initWithRect:NSZeroRect
             options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect
               owner:self
            userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (void)ensureToolbar {
    if (_toolbarPanel)
        return;
    SNKeyPanel *p = [[SNKeyPanel alloc]
        initWithContentRect:NSMakeRect(0, 0, kPinBarW, kPinBarH)
                  styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                    backing:NSBackingStoreBuffered
                      defer:NO];
    p.opaque = NO;
    p.backgroundColor = NSColor.clearColor;
    p.floatingPanel = YES;
    p.hidesOnDeactivate = NO;
    p.hasShadow = NO;
    p.animationBehavior = NSWindowAnimationBehaviorNone;
    p.level = NSFloatingWindowLevel + 1;
    p.collectionBehavior =
        NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    SNPinToolbarView *v = [[SNPinToolbarView alloc] initWithFrame:NSMakeRect(0, 0, kPinBarW, kPinBarH)];
    v.pinView = self;
    p.contentView = v;
    _toolbarPanel = p;
    _toolbarView = v;
}
- (void)repositionToolbar {
    if (!_toolbarPanel || !self.window)
        return;
    CGRect pf = self.window.frame;
    CGRect work = screenForRect(pf).visibleFrame;
    CGFloat x = MAX(NSMinX(work) + 4, MIN(NSMidX(pf) - kPinBarW / 2.0, NSMaxX(work) - kPinBarW - 4));
    // Prefer 6pt above the pin; fall back to 6pt below if near the menu bar.
    CGFloat y = NSMaxY(pf) + 6.0;
    if (y + kPinBarH > NSMaxY(work) - 2.0)
        y = NSMinY(pf) - kPinBarH - 6.0;
    y = MAX(NSMinY(work) + 4, MIN(y, NSMaxY(work) - kPinBarH - 2));
    [_toolbarPanel setFrame:NSMakeRect(round(x), round(y), kPinBarW, kPinBarH) display:YES];
}
- (void)showToolbar {
    if (self.window.ignoresMouseEvents)
        return;
    [_hideBarTimer invalidate];
    _hideBarTimer = nil;
    [self ensureToolbar];
    [self repositionToolbar];
    _toolbarView.needsDisplay = YES;
    [_toolbarPanel orderFrontRegardless];
    self.needsDisplay = YES;
}
- (void)scheduleHideToolbar {
    [_hideBarTimer invalidate];
    __weak SNPinView *weakSelf = self;
    _hideBarTimer = [NSTimer scheduledTimerWithTimeInterval:0.20
                                                    repeats:NO
                                                      block:^(NSTimer *t) {
                                                        (void)t;
                                                        SNPinView *strong = weakSelf;
                                                        if (!strong || strong.hoverPin || strong.hoverBar)
                                                            return;
                                                        [strong.toolbarPanel orderOut:nil];
                                                        strong.needsDisplay = YES;
                                                      }];
}
- (void)hideToolbarNow {
    [_hideBarTimer invalidate];
    _hideBarTimer = nil;
    _hoverBar = NO;
    [_toolbarPanel orderOut:nil];
}
- (void)cleanupAuxPanels {
    [_hudTimer invalidate];
    _hudTimer = nil;
    [_hideBarTimer invalidate];
    _hideBarTimer = nil;
    [_flashTimer invalidate];
    _flashTimer = nil;
    [_toolbarPanel orderOut:nil];
    _toolbarPanel = nil;
    _toolbarView = nil;
    [_hudPanel orderOut:nil];
    _hudPanel = nil;
    _hudView = nil;
}
- (void)showHud:(NSString *)text {
    if (!self.window)
        return;
    if (!_hudPanel) {
        SNKeyPanel *p = [[SNKeyPanel alloc]
            initWithContentRect:NSMakeRect(0, 0, 76, 22)
                      styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                        backing:NSBackingStoreBuffered
                          defer:NO];
        p.opaque = NO;
        p.backgroundColor = NSColor.clearColor;
        p.floatingPanel = YES;
        p.hidesOnDeactivate = NO;
        p.hasShadow = NO;
        p.ignoresMouseEvents = YES;
        p.animationBehavior = NSWindowAnimationBehaviorNone;
        p.level = NSFloatingWindowLevel + 2;
        p.collectionBehavior =
            NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
        SNPinHudView *v = [[SNPinHudView alloc] initWithFrame:NSMakeRect(0, 0, 76, 22)];
        p.contentView = v;
        _hudPanel = p;
        _hudView = v;
    }
    NSDictionary *attrs = @{
        NSFontAttributeName : [NSFont monospacedSystemFontOfSize:11.5 weight:NSFontWeightMedium]
    };
    CGFloat pw = ceil([text sizeWithAttributes:attrs].width) + 18.0;
    CGFloat ph = 22.0;
    CGRect pf = self.window.frame;
    CGRect work = screenForRect(pf).visibleFrame;
    CGFloat x = MAX(NSMinX(work) + 4, MIN(NSMidX(pf) - pw / 2.0, NSMaxX(work) - pw - 4));
    // Place HUD cleanly 6pt below the pin (or above if near dock) so it never covers content.
    CGFloat y = NSMinY(pf) - ph - 6.0;
    if (y < NSMinY(work) + 4.0)
        y = NSMaxY(pf) + 6.0;
    _hudView.text = text;
    [_hudPanel setFrame:NSMakeRect(round(x), round(y), pw, ph) display:YES];
    _hudView.needsDisplay = YES;
    [_hudPanel orderFrontRegardless];

    [_hudTimer invalidate];
    __weak SNPinView *weakSelf = self;
    _hudTimer = [NSTimer scheduledTimerWithTimeInterval:0.75
                                                repeats:NO
                                                  block:^(NSTimer *t) {
                                                    (void)t;
                                                    SNPinView *strong = weakSelf;
                                                    if (!strong)
                                                        return;
                                                    [strong.hudPanel orderOut:nil];
                                                  }];
}
- (void)flashCopy {
    _copiedFlash = YES;
    _toolbarView.needsDisplay = YES;
    [_flashTimer invalidate];
    __weak SNPinView *weakSelf = self;
    _flashTimer = [NSTimer scheduledTimerWithTimeInterval:0.9
                                                  repeats:NO
                                                    block:^(NSTimer *t) {
                                                      (void)t;
                                                      SNPinView *strong = weakSelf;
                                                      if (!strong)
                                                          return;
                                                      strong.copiedFlash = NO;
                                                      strong.toolbarView.needsDisplay = YES;
                                                    }];
}
- (void)mouseEntered:(NSEvent *)e {
    (void)e;
    _hoverPin = YES;
    [self showToolbar];
}
- (void)mouseExited:(NSEvent *)e {
    (void)e;
    _hoverPin = NO;
    [self scheduleHideToolbar];
}
- (void)drawOverlayBlocksInRect:(CGRect)r {
    CGFloat w = NSWidth(r), h = NSHeight(r);
    if (w < 8 || h < 8)
        return;
    for (NSDictionary *b in _overlayBlocks) {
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
}
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    CGRect r = self.bounds;
    [NSColor.textBackgroundColor setFill];
    NSRectFill(r);
    if (_image) {
        [_image drawInRect:r
                  fromRect:NSZeroRect
                 operation:NSCompositingOperationSourceOver
                  fraction:1
            respectFlipped:YES
                     hints:nil];
        if (_overlayActive && _overlayBlocks.count)
            [self drawOverlayBlocksInRect:r];
    } else {
        NSString *value = _text;
        CGRect textRect = r;
        if (_color) {
            int red = [_color[0] intValue], green = [_color[1] intValue], blue = [_color[2] intValue];
            [[NSColor colorWithSRGBRed:red / 255.
                                 green:green / 255.
                                  blue:blue / 255.
                                 alpha:[_color[3] doubleValue] / 255] setFill];
            CGFloat h = MIN(NSHeight(r) * .6, 52 * _zoom);
            NSRectFill(NSMakeRect(0, 0, NSWidth(r), NSHeight(r) - h));
            textRect.origin.y = NSHeight(r) - h;
            textRect.size.height = h;
            value = [NSString
                stringWithFormat:@"#%02X%02X%02X\nrgb(%d, %d, %d)", red, green, blue, red, green, blue];
        }
        [value drawInRect:NSInsetRect(textRect, 8 * _zoom, 6 * _zoom)
            withAttributes:@{
                NSFontAttributeName : [NSFont monospacedSystemFontOfSize:13 * _zoom
                                                                  weight:NSFontWeightRegular],
                NSForegroundColorAttributeName : NSColor.textColor
            }];
    }
    if (!_exporting) {
        BOOL active = _hoverPin || _hoverBar;
        NSColor *border = active ? [NSColor.controlAccentColor colorWithAlphaComponent:0.85]
                                 : [NSColor.separatorColor colorWithAlphaComponent:0.95];
        [border setStroke];
        NSBezierPath *frame = [NSBezierPath bezierPathWithRect:NSInsetRect(r, 0.5, 0.5)];
        frame.lineWidth = 1.0;
        [frame stroke];
    }
}
- (void)emit:(NSString *)kind value:(id)value {
    SNEmit(_ctx, @{@"kind" : kind, @"value" : value ?: NSNull.null});
}
- (void)moved {
    CGRect r = SNFlip(self.window.frame);
    SNEmit(_ctx, @{@"kind" : @"move", @"x" : @(r.origin.x), @"y" : @(r.origin.y)});
}
- (void)scale:(double)value around:(CGPoint)point {
    double old = _zoom;
    _zoom = MAX(.2, MIN(8, value));
    CGRect f = self.window.frame;
    f.origin.x = point.x + (f.origin.x - point.x) * _zoom / old;
    f.origin.y = point.y + (f.origin.y - point.y) * _zoom / old;
    f.size = CGSizeMake(_base.width * _zoom, _base.height * _zoom);
    [self.window setFrame:f display:YES];
    if (_toolbarPanel.isVisible)
        [self repositionToolbar];
    [self showHud:[NSString stringWithFormat:@"%.0f%%", _zoom * 100.0]];
    [self emit:@"resize" value:@(_zoom)];
    [self moved];
}
- (void)resetSize {
    [self scale:1 around:CGPointMake(NSMinX(self.window.frame), NSMaxY(self.window.frame))];
}
- (void)rotateClockwise {
    if (!_image)
        return;
    _transform[@"rotation"] = @(([_transform[@"rotation"] intValue] + 90) % 360);
    [self emit:@"transform" value:_transform];
}
- (void)keyDown:(NSEvent *)e {
    NSString *k = e.charactersIgnoringModifiers.lowercaseString;
    BOOL cmd = (e.modifierFlags & NSEventModifierFlagCommand) != 0;
    BOOL shift = (e.modifierFlags & NSEventModifierFlagShift) != 0;
    if (e.keyCode == 53) {
        [self emit:@"close" value:nil];
    } else if ([k isEqual:@"0"] || [k isEqual:@"1"]) {
        [self resetSize];
    } else if (cmd && [k isEqual:@"c"]) {
        [self flashCopy];
        if (_overlayActive && _overlayBlocks.count)
            [self copyCurrentToPasteboard];
        else
            [self emit:@"copy" value:nil];
    } else if (cmd && [k isEqual:@"s"]) {
        [self emit:@"save" value:nil];
    } else if ([k isEqual:@"r"]) {
        [self rotateClockwise];
    } else if (e.keyCode >= 123 && e.keyCode <= 126) {
        CGFloat step = shift ? 10.0 : 1.0;
        CGFloat dx = ((e.keyCode == 124) - (e.keyCode == 123)) * step;
        CGFloat dy = ((e.keyCode == 126) - (e.keyCode == 125)) * step;
        CGPoint o = self.window.frame.origin;
        [self.window setFrameOrigin:CGPointMake(o.x + dx, o.y + dy)];
        if (_toolbarPanel.isVisible)
            [self repositionToolbar];
        [self moved];
    } else {
        [super keyDown:e];
    }
}
- (BOOL)performKeyEquivalent:(NSEvent *)e {
    if (e.modifierFlags & NSEventModifierFlagCommand) {
        NSString *k = e.charactersIgnoringModifiers.lowercaseString;
        if ([k isEqual:@"c"] || [k isEqual:@"s"] || [k isEqual:@"r"]) {
            [self keyDown:e];
            return YES;
        }
    }
    return [super performKeyEquivalent:e];
}
- (void)scrollWheel:(NSEvent *)e {
    double delta = e.scrollingDeltaY * (e.hasPreciseScrollingDeltas ? .004 : .06);
    if (e.modifierFlags & NSEventModifierFlagOption) {
        self.window.alphaValue = MAX(.15, MIN(1, self.window.alphaValue + delta));
        [self showHud:[NSString stringWithFormat:@"◐ %.0f%%", self.window.alphaValue * 100.0]];
        [self emit:@"opacity" value:@(self.window.alphaValue)];
    } else {
        [self scale:_zoom * exp(delta) around:NSEvent.mouseLocation];
    }
}
- (void)menuAction:(NSMenuItem *)item {
    switch (item.tag) {
    case 10:
        [self emit:@"translate" value:nil];
        return;
    case 11:
        [self emit:@"ocr" value:nil];
        return;
    case 0:
        _transform[@"rotation"] = @(([_transform[@"rotation"] intValue] + 90) % 360);
        break;
    case 1:
        _transform[@"flip_x"] = @(![_transform[@"flip_x"] boolValue]);
        break;
    case 2:
        _transform[@"flip_y"] = @(![_transform[@"flip_y"] boolValue]);
        break;
    case 3:
        self.window.ignoresMouseEvents = YES;
        [self hideToolbarNow];
        [self emit:@"through" value:@YES];
        return;
    case 4:
        [self emit:@"save" value:nil];
        return;
    case 5:
        [self resetSize];
        return;
    default:
        [self emit:@"close" value:nil];
        return;
    }
    [self emit:@"transform" value:_transform];
}
- (void)more:(NSEvent *)e fromView:(NSView *)v {
    NSMenu *menu = [NSMenu new];
    menu.autoenablesItems = NO;
    if (_image) {
        NSString *transTitle =
            _overlayActive ? (_english ? @"Show original" : @"取消翻译")
                           : (_english ? @"Translate image" : @"翻译图片");
        NSMenuItem *tItem = [menu addItemWithTitle:transTitle action:@selector(menuAction:) keyEquivalent:@""];
        tItem.target = self;
        tItem.tag = 10;
        NSMenuItem *oItem = [menu addItemWithTitle:_english ? @"OCR & text…" : @"识字与译文…"
                                            action:@selector(menuAction:)
                                     keyEquivalent:@""];
        oItem.target = self;
        oItem.tag = 11;
        [menu addItem:[NSMenuItem separatorItem]];
    }
    NSArray *items = _english
                         ? @[
                               @"Rotate 90°",
                               @"Flip horizontally",
                               @"Flip vertically",
                               @"Click through",
                               @"Save as PNG",
                               @"Actual size",
                               @"Close"
                           ]
                         : @[
                               @"旋转 90°",
                               @"水平翻转",
                               @"垂直翻转",
                               @"鼠标穿透",
                               @"另存为 PNG",
                               @"还原大小",
                               @"关闭"
                           ];
    for (NSInteger i = 0; i < 7; i++) {
        if (i == 3 || i == 6)
            [menu addItem:[NSMenuItem separatorItem]];
        NSMenuItem *item = [menu addItemWithTitle:items[i] action:@selector(menuAction:) keyEquivalent:@""];
        item.target = self;
        item.tag = i;
        item.enabled = i >= 3 || _image != nil;
    }
    [NSMenu popUpContextMenu:menu withEvent:e forView:v];
}
- (void)rightMouseDown:(NSEvent *)e {
    [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self];
    [self more:e fromView:self];
}
- (void)mouseDown:(NSEvent *)e {
    [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self];
    if (e.clickCount == 2) {
        [self emit:@"close" value:nil];
        return;
    }
    _start = NSEvent.mouseLocation;
    _origin = self.window.frame.origin;
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    (void)session;
    (void)context;
    return NSDragOperationCopy;
}
- (NSData *)snapshotPng {
    NSBitmapImageRep *rep;
    if (_image && !(_overlayActive && _overlayBlocks.count)) {
        CGImageRef cg = [_image CGImageForProposedRect:NULL context:nil hints:nil];
        if (!cg)
            return nil;
        rep = [[NSBitmapImageRep alloc] initWithCGImage:cg];
    } else {
        _exporting = YES;
        rep = [self bitmapImageRepForCachingDisplayInRect:self.bounds];
        [self cacheDisplayInRect:self.bounds toBitmapImageRep:rep];
        _exporting = NO;
        self.needsDisplay = YES;
    }
    return [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
}
- (void)copyCurrentToPasteboard {
    NSData *png = [self snapshotPng];
    if (!png.length)
        return;
    NSPasteboard *pb = NSPasteboard.generalPasteboard;
    [pb clearContents];
    [pb setData:png forType:NSPasteboardTypePNG];
}
- (void)dragOut:(NSEvent *)e fromView:(NSView *)sourceView {
    NSData *png = [self snapshotPng];
    if (!png.length)
        return;
    char *path = sn_drag_path(png.bytes, png.length);
    if (!path)
        return;
    NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
    sn_drop_path(path);
    NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:url];
    NSImage *preview = [[NSImage alloc] initWithData:png];
    CGSize previewSz = NSMakeSize(MIN(120, MAX(32, NSWidth(self.bounds))),
                                  MIN(120, MAX(32, NSHeight(self.bounds))));
    [item setDraggingFrame:NSMakeRect(0, 0, previewSz.width, previewSz.height) contents:preview];
    [sourceView beginDraggingSessionWithItems:@[ item ]
                                        event:e
                                       source:(id<NSDraggingSource>)sourceView];
    [self emit:@"drag" value:nil];
}
- (void)mouseDragged:(NSEvent *)e {
    if (isnan(_start.x))
        return;
    [self hideToolbarNow];
    CGPoint p = NSEvent.mouseLocation;
    [self.window setFrameOrigin:CGPointMake(_origin.x + p.x - _start.x, _origin.y + p.y - _start.y)];
    [self moved];
}
- (BOOL)loadImage:(NSDictionary *)a bytes:(NSData *)bytes {
    CGImageRef cg = SNImage(a, bytes);
    if (!cg)
        return NO;
    _image = [[NSImage alloc] initWithCGImage:cg size:NSZeroSize];
    CGImageRelease(cg);
    self.needsDisplay = YES;
    return YES;
}
- (void)layoutPin:(NSDictionary *)a {
    NSWindow *panel = self.window;
    CGRect r = SNFlip(panel.frame);
    NSArray *pos = SNValue(a[@"position"]), *base = a[@"base"];
    if (base)
        _base = CGSizeMake([base[0] doubleValue], [base[1] doubleValue]);
    if (pos)
        r.origin = CGPointMake([pos[0] doubleValue], [pos[1] doubleValue]);
    if (SNValue(a[@"scale"]))
        _zoom = MAX(.2, MIN(8, [a[@"scale"] doubleValue]));
    r.size = CGSizeMake(_base.width * _zoom, _base.height * _zoom);
    if (SNValue(a[@"opacity"]))
        panel.alphaValue = MAX(.15, MIN(1, [a[@"opacity"] doubleValue]));
    if (SNValue(a[@"saved"]))
        _saved = [a[@"saved"] boolValue];
    if (SNValue(a[@"through"])) {
        panel.ignoresMouseEvents = [a[@"through"] boolValue];
        if (panel.ignoresMouseEvents)
            [self hideToolbarNow];
    }
    if (SNValue(a[@"transform"]))
        _transform = [a[@"transform"] mutableCopy];
    [panel setFrame:SNFlip(r) display:YES];
    if (_toolbarPanel.isVisible) {
        [self repositionToolbar];
        _toolbarView.needsDisplay = YES;
    }
    self.needsDisplay = YES;
}
@end

id SNPin(NSDictionary *a, NSData *bytes) {
    static NSMutableDictionary<NSString *, SNKeyPanel *> *pins;
    if (!pins)
        pins = [NSMutableDictionary dictionary];
    NSString *key = a[@"id"], *op = a[@"op"];
    SNKeyPanel *panel = pins[key];
    SNPinView *view = (SNPinView *)panel.contentView;
    uint64_t generation = [a[@"generation"] unsignedLongLongValue];
    if ([op isEqual:@"inspect"])
        return SNInspector(a[@"payload"], [a[@"ctx"] unsignedLongLongValue]);
    if ([op isEqual:@"pinOpen"]) {
        if (panel)
            return SNError(@"pin_already_open");
        NSDictionary *record = a[@"record"];
        panel = [[SNKeyPanel alloc]
            initWithContentRect:NSMakeRect(0, 0, 1, 1)
                      styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                        backing:NSBackingStoreBuffered
                          defer:NO];
        panel.floatingPanel = YES;
        panel.hidesOnDeactivate = NO;
        panel.hasShadow = NO;
        panel.animationBehavior = NSWindowAnimationBehaviorNone;
        panel.level = NSFloatingWindowLevel;
        panel.identifier = @"SancePin";
        panel.collectionBehavior =
            NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
        view = [[SNPinView alloc] initWithFrame:panel.contentView.bounds];
        view.ctx = [a[@"ctx"] unsignedLongLongValue];
        view.generation = generation;
        view.english = [a[@"language"] hasPrefix:@"en"];
        view.text = a[@"text"];
        view.color = a[@"color"];
        if (bytes.length && ![view loadImage:a bytes:bytes])
            return SNError(@"invalid_image");
        panel.contentView = view;
        [view layoutPin:@{
            @"base" : a[@"base"],
            @"position" : @[ record[@"x"], record[@"y"] ],
            @"scale" : record[@"scale"],
            @"through" : record[@"click_through"],
            @"opacity" : record[@"opacity"],
            @"saved" : a[@"saved"],
            @"transform" : record[@"transform"]
        }];
        pins[key] = panel;
        [panel orderFrontRegardless];
        [view emit:@"opened" value:nil];
        return @YES;
    }
    if (!panel || view.generation != generation)
        return SNError(@"stale_pin");
    if ([op isEqual:@"pinClose"]) {
        [pins removeObjectForKey:key];
        [view cleanupAuxPanels];
        [panel orderOut:nil];
        SNCloseInspector(view.ctx);
        [view emit:@"closed" value:nil];
    } else if ([op isEqual:@"pinFront"])
        [panel orderFrontRegardless];
    else if ([op isEqual:@"pinOverlay"]) {
        id blocks = SNValue(a[@"blocks"]);
        if ([blocks isKindOfClass:NSArray.class])
            view.overlayBlocks = blocks;
        if (SNValue(a[@"active"]))
            view.overlayActive = [a[@"active"] boolValue];
        if (SNValue(a[@"loading"]))
            view.overlayLoading = [a[@"loading"] boolValue];
        if (view.overlayLoading)
            [view showHud:view.english ? @"Translating…" : @"翻译中…"];
        view.needsDisplay = YES;
        view.toolbarView.needsDisplay = YES;
    } else {
        if ([op isEqual:@"pinImage"] && ![view loadImage:a bytes:bytes])
            return SNError(@"invalid_image");
        if ([op isEqual:@"pinImage"]) {
            view.overlayBlocks = nil;
            view.overlayActive = NO;
            view.overlayLoading = NO;
        }
        [view layoutPin:a];
    }
    return @YES;
}
