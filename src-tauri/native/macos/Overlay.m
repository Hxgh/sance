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

static void label(NSString *s, CGRect r) {
    NSMutableParagraphStyle *style = [NSMutableParagraphStyle new];
    style.alignment = NSTextAlignmentCenter;
    style.lineBreakMode = NSLineBreakByTruncatingTail;
    [s drawInRect:NSOffsetRect(r, 0, (r.size.height - 16) / 2)
        withAttributes:@{
            NSFontAttributeName : [NSFont systemFontOfSize:12 weight:NSFontWeightMedium],
            NSForegroundColorAttributeName : NSColor.whiteColor,
            NSParagraphStyleAttributeName : style
        }];
}
static void plate(CGRect r) {
    [[NSColor colorWithWhite:0.12 alpha:1] setFill];
    [[NSBezierPath bezierPathWithRoundedRect:r xRadius:6 yRadius:6] fill];
}
static CGPoint handle(CGRect r, int i) {
    return CGPointMake(NSMinX(r) + i % 3 * r.size.width / 2, NSMinY(r) + i / 3 * r.size.height / 2);
}
@interface SNOverlay : NSView
@property(weak) SNCaptureSession *capture;
@property(strong) NSImage *image;
@property(strong) NSData *data;
@property CGSize pixels;
@property CGRect screen, work, initial, bar;
@property CGPoint start;
@property int drag;
@property BOOL down;
@property(copy) NSArray<NSValue *> *parents;
@property NSInteger depth;
@property double latchX, latchY;
@end
@implementation SNOverlay
- (BOOL)isFlipped {
    return YES;
}
- (BOOL)acceptsFirstResponder {
    return YES;
}
- (BOOL)acceptsFirstMouse:(NSEvent *)event {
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
- (void)hover:(NSEvent *)e {
    SNCaptureSession *s = self.capture;
    if (!s.active || self.down)
        return;
    CGPoint p = [self point:e];
    s.cursor = p;
    if (!contains(self.screen, p))
        return;
    if (!self.window.keyWindow)
        [self.window makeKeyWindow];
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
- (void)scrollWheel:(NSEvent *)e {
    if (self.capture.locked || !self.parents.count || !e.scrollingDeltaY)
        return;
    self.depth = (self.depth + (e.scrollingDeltaY < 0 ? 1 : -1) + (NSInteger)self.parents.count) %
                 (NSInteger)self.parents.count;
    self.capture.selection = self.parents[self.depth].rectValue;
    [self refresh];
}
- (void)cancel {
    [self.capture finish:@{@"kind" : @"cancel"}];
}
- (void)rightMouseDown:(NSEvent *)e {
    [self cancel];
}

- (void)mouseDown:(NSEvent *)e {
    SNCaptureSession *s = self.capture;
    ++s.revision;
    CGPoint p = [self point:e];
    s.cursor = p;
    self.initial = s.selection;
    CGPoint local = [self convertPoint:e.locationInWindow fromView:nil];
    if (s.locked && contains(self.bar, local)) {
        NSInteger index = (local.x - self.bar.origin.x) / 72;
        if (index == 4)
            [self cancel];
        else
            [s commit:@[ @"copy", @"pin", @"save", @"ocr" ][index]];
        return;
    }
    if (e.clickCount == 2 && contains(s.selection, p)) {
        [s commit:@"copy"];
        return;
    }
    if (e.modifierFlags & NSEventModifierFlagControl) {
        s.locked = NO;
        s.selection = CGRectZero;
        s.source = nil;
    }
    self.start = p;
    self.down = YES;
    self.drag = -1;
    _latchX = _latchY = NAN;
    if (s.locked) {
        for (int i = 0; i < 9; i++)
            if (i != 4) {
                CGPoint h = handle(self.initial, i);
                if (fabs(p.x - h.x) <= 5 && fabs(p.y - h.y) <= 5) {
                    self.drag = i;
                    return;
                }
            }
        if (contains(self.initial, p))
            self.drag = 4;
    }
}
- (void)mouseDragged:(NSEvent *)e {
    if (!self.down)
        return;
    SNCaptureSession *s = self.capture;
    CGPoint p = [self point:e];
    s.cursor = p;
    CGRect r = self.initial;
    if (self.drag == 4) {
        s.selection = CGRectOffset(r, p.x - self.start.x, p.y - self.start.y);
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
    self.capture.locked = !CGRectIsEmpty(self.capture.selection);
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
        [NSString stringWithFormat:@"rgb(%u, %u, %u)", b[2], b[1], b[0]]
    ];
}
- (void)keyDown:(NSEvent *)e {
    SNCaptureSession *s = self.capture;
    NSString *k = e.charactersIgnoringModifiers.lowercaseString;
    BOOL shift = e.modifierFlags & NSEventModifierFlagShift;
    if (e.keyCode == 53)
        [self cancel];
    else if (e.keyCode == 36 || e.keyCode == 76)
        [s commit:@"copy"];
    else if (e.keyCode == 99)
        [s commit:@"pin"];
    else if ([k isEqual:@"s"] && (e.modifierFlags & NSEventModifierFlagCommand))
        [s commit:@"save"];
    else if ([k isEqual:@"c"]) {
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
            r.size.width += dx;
            r.size.height += dy;
        } else
            r = CGRectOffset(r, dx, dy);
        if (!CGRectIsEmpty(r))
            s.selection = r;
        [self refresh];
    }
}
- (BOOL)performKeyEquivalent:(NSEvent *)e {
    if ((e.modifierFlags & NSEventModifierFlagCommand) &&
        [e.charactersIgnoringModifiers.lowercaseString isEqual:@"s"]) {
        [self keyDown:e];
        return YES;
    }
    return [super performKeyEquivalent:e];
}

- (void)drawRect:(NSRect)dirty {
    SNCaptureSession *s = self.capture;
    CGRect r = CGRectOffset(s.selection, -_screen.origin.x, -_screen.origin.y);
    [_image drawInRect:self.bounds
              fromRect:NSZeroRect
             operation:NSCompositingOperationCopy
              fraction:1
        respectFlipped:YES
                 hints:nil];
    NSBezierPath *mask = [NSBezierPath bezierPathWithRect:self.bounds];
    [mask appendBezierPathWithRect:r];
    mask.windingRule = NSWindingRuleEvenOdd;
    [[NSColor colorWithWhite:0 alpha:.42] setFill];
    [mask fill];
    self.bar = CGRectZero;
    if (!CGRectIsEmpty(r) && CGRectIntersectsRect(self.bounds, r)) {
        CGFloat line = 1 / self.window.backingScaleFactor;
        [NSColor.controlAccentColor setFill];
        NSFrameRectWithWidth(r, line);
        [NSColor.whiteColor setFill];
        for (int i = 0; i < 9; i++)
            if (i != 4) {
                CGPoint p = handle(r, i);
                NSRectFill(NSMakeRect(p.x - 3, p.y - 3, 6, 6));
            }
        NSRect work = CGRectOffset(_work, -_screen.origin.x, -_screen.origin.y);
        NSString *title =
            [NSString stringWithFormat:@"%.0f × %.0f%@", r.size.width * _pixels.width / _screen.size.width,
                                       r.size.height * _pixels.height / _screen.size.height,
                                       s.source ? [@" · " stringByAppendingString:s.source] : @""];
        CGRect pill = CGRectMake(clamp(NSMinX(r), NSMinX(work), NSMaxX(work) - 196),
                                 clamp(NSMinY(r) - 32, NSMinY(work), NSMaxY(work) - 24), 196, 24);
        plate(pill);
        label(title, pill);
        if (s.locked && !self.down) {
            CGFloat y = NSMaxY(r) + 10;
            if (y + 34 > NSMaxY(work))
                y = NSMinY(r) - 44;
            self.bar = CGRectMake(clamp(NSMaxX(r) - 360, NSMinX(work), NSMaxX(work) - 360),
                                  clamp(y, NSMinY(work), NSMaxY(work) - 34), 360, 34);
            plate(self.bar);
            NSArray *actions = @[ @"复制 ↵", @"贴图 F3", @"保存 ⌘S", @"OCR", @"取消 Esc" ];
            for (int i = 0; i < 5; i++)
                label(actions[i], CGRectMake(_bar.origin.x + 72 * i, _bar.origin.y, 72, 34));
        }
    }
    if (contains(_screen, s.cursor) && (!s.locked || self.down)) {
        CGFloat x = s.cursor.x - _screen.origin.x, y = s.cursor.y - _screen.origin.y;
        CGRect loupe = CGRectMake(x + 166 > NSWidth(self.bounds) ? x - 166 : x + 18,
                                  y + 158 > NSHeight(self.bounds) ? y - 158 : y + 18, 148, 140);
        plate(loupe);
        [NSGraphicsContext saveGraphicsState];
        NSRectClip(NSInsetRect(CGRectMake(loupe.origin.x, loupe.origin.y, 148, 98), 5, 5));
        CGFloat sx = _pixels.width / _screen.size.width, sy = _pixels.height / _screen.size.height;
        CGFloat cx = NSMidX(loupe), cy = NSMinY(loupe) + 49;
        NSGraphicsContext.currentContext.imageInterpolation = NSImageInterpolationNone;
        [_image drawInRect:CGRectMake(cx - (floor(x * sx) + .5) * 8, cy - (floor(y * sy) + .5) * 8,
                                      _pixels.width * 8, _pixels.height * 8)
                  fromRect:NSZeroRect
                 operation:NSCompositingOperationCopy
                  fraction:1
            respectFlipped:YES
                     hints:@{NSImageHintInterpolation : @(NSImageInterpolationNone)}];
        [NSColor.whiteColor setFill];
        NSFrameRectWithWidth(NSMakeRect(cx - 4, cy - 4, 8, 8), 1);
        NSRectFill(NSMakeRect(cx, cy - 44, 1, 40));
        NSRectFill(NSMakeRect(cx, cy + 4, 1, 40));
        NSRectFill(NSMakeRect(cx - 69, cy, 65, 1));
        NSRectFill(NSMakeRect(cx + 4, cy, 65, 1));
        [NSGraphicsContext restoreGraphicsState];
        NSArray *colors = self.colors;
        for (int i = 0; i < 2; i++)
            label(colors[i], CGRectMake(loupe.origin.x, loupe.origin.y + 98 + 18 * i, 148, 18));
    }
}
@end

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
