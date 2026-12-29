#import "SanceNative.h"
#import <QuartzCore/QuartzCore.h>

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

@interface SNPinView : NSView <NSDraggingSource>
@property uint64_t ctx, generation;
@property(strong) NSImage *image;
@property(copy) NSString *text;
@property(copy) NSArray *color;
@property BOOL saved, english, hover, grip, exporting, copiedFlash;
@property NSInteger hoveredBtn;
@property CGFloat toolbarAlpha, hudAlpha;
@property(copy) NSString *hudText;
@property(strong) NSTimer *hudTimer, *fadeTimer, *flashTimer;
@property CGSize base;
@property CGFloat zoom;
@property CGPoint start, origin;
@property(strong) NSTrackingArea *tracking;
@property(strong) NSMutableDictionary *transform;
@end

@implementation SNPinView
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self)
        _hoveredBtn = -1;
    return self;
}
- (void)dealloc {
    [_hudTimer invalidate];
    [_fadeTimer invalidate];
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
             options:NSTrackingMouseEnteredAndExited | NSTrackingMouseMoved |
                     NSTrackingActiveAlways | NSTrackingInVisibleRect
               owner:self
            userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (CGRect)toolbarRect {
    CGFloat w = NSWidth(self.bounds);
    CGFloat cell = MIN(28.0, MAX(18.0, (w - 16.0) / 6.0));
    CGFloat barW = MIN(w - 8.0, cell * 6.0 + 8.0);
    CGFloat x = MAX(4.0, round((w - barW) / 2.0));
    return NSMakeRect(x, 6.0, MAX(barW, 0), 28.0);
}
- (CGRect)buttonRect:(NSInteger)index {
    CGRect bar = self.toolbarRect;
    CGFloat cell = MAX(1.0, (bar.size.width - 8.0) / 6.0);
    return NSMakeRect(bar.origin.x + 4.0 + index * cell, bar.origin.y + 3.0, cell, 22.0);
}
- (NSInteger)hitButton:(CGPoint)p {
    if (_toolbarAlpha <= 0.05)
        return -1;
    CGRect bar = self.toolbarRect;
    if (!NSPointInRect(p, bar))
        return -1;
    for (NSInteger i = 0; i < 6; i++) {
        if (NSPointInRect(p, [self buttonRect:i]))
            return i;
    }
    return -1;
}
- (void)stepFade {
    CGFloat target = _hover ? 1.0 : 0.0;
    CGFloat delta = target - _toolbarAlpha;
    if (fabs(delta) < 0.06 || SNReduceMotion()) {
        _toolbarAlpha = target;
        [_fadeTimer invalidate];
        _fadeTimer = nil;
    } else {
        _toolbarAlpha += delta * 0.35;
    }
    self.needsDisplay = YES;
}
- (void)animateToolbar {
    if (SNReduceMotion()) {
        _toolbarAlpha = _hover ? 1.0 : 0.0;
        self.needsDisplay = YES;
        return;
    }
    if (!_fadeTimer) {
        __weak SNPinView *weakSelf = self;
        _fadeTimer = [NSTimer scheduledTimerWithTimeInterval:1.0 / 60.0
                                                     repeats:YES
                                                       block:^(NSTimer *t) {
                                                         SNPinView *strong = weakSelf;
                                                         if (!strong)
                                                             [t invalidate];
                                                         else
                                                             [strong stepFade];
                                                       }];
    }
}
- (void)showHud:(NSString *)text {
    _hudText = [text copy];
    _hudAlpha = 1.0;
    [_hudTimer invalidate];
    __weak SNPinView *weakSelf = self;
    _hudTimer = [NSTimer scheduledTimerWithTimeInterval:0.75
                                                repeats:NO
                                                  block:^(NSTimer *t) {
                                                    (void)t;
                                                    SNPinView *strong = weakSelf;
                                                    if (!strong)
                                                        return;
                                                    strong.hudAlpha = 0.0;
                                                    strong.hudText = nil;
                                                    strong.needsDisplay = YES;
                                                  }];
    self.needsDisplay = YES;
}
- (void)flashCopy {
    _copiedFlash = YES;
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
                                                      strong.needsDisplay = YES;
                                                    }];
    self.needsDisplay = YES;
}
- (void)mouseEntered:(NSEvent *)e {
    (void)e;
    self.hover = YES;
    [self animateToolbar];
}
- (void)mouseExited:(NSEvent *)e {
    (void)e;
    self.hover = NO;
    self.hoveredBtn = -1;
    [self animateToolbar];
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
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    CGRect r = self.bounds;
    [NSColor.textBackgroundColor setFill];
    NSRectFill(r);
    if (_image)
        [_image drawInRect:r
                  fromRect:NSZeroRect
                 operation:NSCompositingOperationSourceOver
                  fraction:1
            respectFlipped:YES
                     hints:nil];
    else {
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
        NSColor *border = _hover ? [NSColor.controlAccentColor colorWithAlphaComponent:0.85]
                                 : [NSColor.separatorColor colorWithAlphaComponent:0.95];
        [border setStroke];
        NSBezierPath *frame = [NSBezierPath bezierPathWithRect:NSInsetRect(r, 0.5, 0.5)];
        frame.lineWidth = 1.0;
        [frame stroke];
    }
    if (_toolbarAlpha > 0.02 && !_exporting && NSWidth(r) >= 120) {
        CGRect bar = self.toolbarRect;
        NSBezierPath *bg = [NSBezierPath bezierPathWithRoundedRect:bar xRadius:7 yRadius:7];
        [[NSColor colorWithWhite:0.09 alpha:0.92 * _toolbarAlpha] setFill];
        [bg fill];
        [[NSColor colorWithWhite:1.0 alpha:0.16 * _toolbarAlpha] setStroke];
        bg.lineWidth = 1;
        [bg stroke];

        NSArray<NSString *> *icons = @[
            @"circle.grid.2x3.fill",
            _saved ? @"bookmark.fill" : @"bookmark",
            @"text.viewfinder",
            @"translate",
            _copiedFlash ? @"checkmark" : @"doc.on.doc",
            @"ellipsis",
        ];
        CGFloat pt = bar.size.width < 160 ? 11.0 : 12.5;
        for (NSInteger i = 0; i < 6; i++) {
            CGRect btn = [self buttonRect:i];
            if (_hoveredBtn == i) {
                [[NSColor colorWithWhite:1.0 alpha:0.16 * _toolbarAlpha] setFill];
                [[NSBezierPath bezierPathWithRoundedRect:btn xRadius:5 yRadius:5] fill];
            }
            NSColor *tint =
                (i == 1 && _saved) || (i == 4 && _copiedFlash)
                    ? [NSColor.controlAccentColor colorWithAlphaComponent:_toolbarAlpha]
                    : [NSColor colorWithWhite:1.0 alpha:0.94 * _toolbarAlpha];
            drawSymbolTintedPin(icons[i], btn, pt, tint);
        }
    }
    if (_hudAlpha > 0.02 && _hudText.length && !_exporting) {
        NSDictionary *attrs = @{
            NSFontAttributeName : [NSFont monospacedSystemFontOfSize:11.5 weight:NSFontWeightMedium],
            NSForegroundColorAttributeName : [NSColor colorWithWhite:1.0 alpha:_hudAlpha]
        };
        CGSize sz = [_hudText sizeWithAttributes:attrs];
        CGFloat pw = sz.width + 16, ph = 22;
        CGRect hud = NSMakeRect(round((NSWidth(r) - pw) / 2), round(NSHeight(r) - ph - 8), pw, ph);
        NSBezierPath *pill = [NSBezierPath bezierPathWithRoundedRect:hud xRadius:6 yRadius:6];
        [[NSColor colorWithWhite:0.09 alpha:0.90 * _hudAlpha] setFill];
        [pill fill];
        [[NSColor colorWithWhite:1.0 alpha:0.16 * _hudAlpha] setStroke];
        pill.lineWidth = 1;
        [pill stroke];
        [_hudText drawAtPoint:NSMakePoint(hud.origin.x + 8, hud.origin.y + (ph - sz.height) / 2)
               withAttributes:attrs];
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
- (void)more:(NSEvent *)e {
    NSMenu *menu = [NSMenu new];
    menu.autoenablesItems = NO;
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
    [NSMenu popUpContextMenu:menu withEvent:e forView:self];
}
- (void)rightMouseDown:(NSEvent *)e {
    [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self];
    [self more:e];
}
- (void)mouseDown:(NSEvent *)e {
    [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self];
    _grip = NO;
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    NSInteger btn = [self hitButton:p];
    if (btn >= 0) {
        switch (btn) {
        case 0:
            _grip = YES;
            break;
        case 1:
            _saved = !_saved;
            self.needsDisplay = YES;
            [self emit:@"keep" value:@(_saved)];
            break;
        case 2:
            [self emit:@"ocr" value:nil];
            break;
        case 3:
            [self emit:@"translate" value:nil];
            break;
        case 4:
            [self flashCopy];
            [self emit:@"copy" value:nil];
            break;
        default:
            [self more:e];
            break;
        }
        _start = CGPointMake(NAN, NAN);
        return;
    }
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
- (void)dragOut:(NSEvent *)e {
    NSBitmapImageRep *rep;
    if (_image) {
        CGImageRef cg = [_image CGImageForProposedRect:NULL context:nil hints:nil];
        if (!cg)
            return;
        rep = [[NSBitmapImageRep alloc] initWithCGImage:cg];
    } else {
        _exporting = YES;
        rep = [self bitmapImageRepForCachingDisplayInRect:self.bounds];
        [self cacheDisplayInRect:self.bounds toBitmapImageRep:rep];
        _exporting = NO;
        self.needsDisplay = YES;
    }
    NSData *png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
    if (!png.length)
        return;
    char *path = sn_drag_path(png.bytes, png.length);
    if (!path)
        return;
    NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
    sn_drop_path(path);
    NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:url];
    NSImage *preview = [[NSImage alloc] initWithData:png];
    [item setDraggingFrame:self.bounds contents:preview];
    [self beginDraggingSessionWithItems:@[ item ] event:e source:self];
    [self emit:@"drag" value:nil];
}
- (void)mouseDragged:(NSEvent *)e {
    if (_grip) {
        _grip = NO;
        [self dragOut:e];
        return;
    }
    if (isnan(_start.x))
        return;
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
    if (SNValue(a[@"through"]))
        panel.ignoresMouseEvents = [a[@"through"] boolValue];
    if (SNValue(a[@"transform"]))
        _transform = [a[@"transform"] mutableCopy];
    [panel setFrame:SNFlip(r) display:YES];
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
        [panel orderOut:nil];
        SNCloseInspector(view.ctx);
        [view emit:@"closed" value:nil];
    } else if ([op isEqual:@"pinFront"])
        [panel orderFrontRegardless];
    else {
        if ([op isEqual:@"pinImage"] && ![view loadImage:a bytes:bytes])
            return SNError(@"invalid_image");
        [view layoutPin:a];
    }
    return @YES;
}
