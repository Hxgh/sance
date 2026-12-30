// Exercise the native drawing and event paths with a synthetic frozen display.
// Only the Rust callbacks are replaced; snap geometry is tested in core/snap.rs.
#import "../src-tauri/native/macos/Capture.m"
#import "../src-tauri/native/macos/Overlay.m"
#import <assert.h>

@implementation SNKeyPanel
- (BOOL)canBecomeKeyWindow { return YES; }
@end
static NSData *baked;
static BOOL acceptBake = YES;
bool sn_annotated(uint64_t ctx, const uint8_t *data, uint32_t w, uint32_t h) {
    assert(ctx == 1 && w == 480 && h == 240);
    baked = [NSData dataWithBytes:data length:w * h * 4];
    return acceptBake;
}
double sn_flip(double height, double y, double h) { return height - y - h; }
CGRect sn_edge(uint64_t ctx, CGPoint p, CGRect bounds) {
    assert(ctx == 1 && contains(bounds, p));
    return CGRectInset(bounds, 20, 20);
}
CGPoint sn_snap(uint64_t ctx, CGRect moving, CGPoint *latch) {
    assert(ctx == 1 && latch);
    return moving.origin;
}
bool sn_frame(uint64_t ctx, uint32_t display, CGRect bounds, const uint8_t *bytes,
              uint32_t width, uint32_t height) {
    (void)ctx; (void)display; (void)bounds; (void)bytes; (void)width; (void)height;
    abort();
}
bool sn_accessibility_access(void) { return false; }
BOOL SNOpenPrivacyPane(NSString *pane) { (void)pane; abort(); }
static NSDictionary *lastEvent;
void SNEmit(uint64_t ctx, NSDictionary *event) {
    assert(ctx == 1);
    lastEvent = event;
}

static void testWindows(NSPanel *panel) {
    NSMutableDictionary *apps = [NSMutableDictionary dictionary];
    CGRect r = SNFlip(panel.frame);
    NSMutableDictionary *w = [@{ (__bridge id)kCGWindowNumber : @(panel.windowNumber),
        (__bridge id)kCGWindowOwnerPID : @(getpid()), (__bridge id)kCGWindowLayer : @0,
        (__bridge id)kCGWindowAlpha : @1, (__bridge id)kCGWindowIsOnscreen : @YES } mutableCopy];
    assert(!snapWindow(w, r, apps)); // hidden
    [panel orderFrontRegardless];
    assert(!snapWindow(w, r, apps)); // borderless helper
    panel.identifier = @"SancePin";
    w[(__bridge id)kCGWindowLayer] = @(NSFloatingWindowLevel);
    assert(snapWindow(w, r, apps));
    w[(__bridge id)kCGWindowAlpha] = @0;
    assert(!snapWindow(w, r, apps));
    w[(__bridge id)kCGWindowAlpha] = @1;
    for (NSNumber *layer in @[ @(-1), @20, @24, @(NSScreenSaverWindowLevel) ]) {
        w[(__bridge id)kCGWindowLayer] = layer;
        assert(!snapWindow(w, r, apps));
    }
    [panel orderOut:nil];
}

static void testHover(SNOverlay *view) {
    SNCaptureSession *s = view.capture;
    CGRect r = CGRectInset(view.screen, 10, 10);
    s.windows = @[ @{ @"pid": @(getpid()), @"window_id": @1, @"rect": SNRect(r) },
                   @{ @"pid": @(getpid()), @"window_id": @2, @"rect": SNRect(view.screen) } ];
    NSEvent *move = [NSEvent mouseEventWithType:NSEventTypeMouseMoved location:NSMakePoint(120,60)
        modifierFlags:0 timestamp:0 windowNumber:view.window.windowNumber context:nil
        eventNumber:1 clickCount:0 pressure:0];
    [view mouseMoved:move];
    assert(CGRectEqualToRect(s.selection, r));
    NSDate *until = [NSDate dateWithTimeIntervalSinceNow:1];
    while (view.parents.count < 2 && until.timeIntervalSinceNow > 0)
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
    assert(view.parents.count == 2 && CGRectEqualToRect(s.selection, r));
    [view cycleDepth:1];
    [view mouseMoved:move];
    assert(CGRectEqualToRect(s.selection, CGRectInset(r, 20, 20)));
    [view cycleDepth:-1];
    assert(CGRectEqualToRect(s.selection, r));
}

static void testRedaction(SNOverlay *view) {
    assert(mosaicBlockForStrength(.15) == 4 && mosaicBlockForStrength(.32) == 7 &&
           mosaicBlockForStrength(1) == 20);
    assert(frostedSigmaForStrength(.15) >= 2.4 && frostedSigmaForStrength(.15) <= 2.6);
    assert(frostedSigmaForStrength(.32) >= 5.5 && frostedSigmaForStrength(.32) <= 6.2);
    assert(frostedSigmaForStrength(.68) > frostedSigmaForStrength(.32) &&
           frostedSigmaForStrength(1.0) >= 21.5);
    SNCaptureSession *s = view.capture;
    s.selection = view.screen;
    s.mosaicStyle = SNRedactFrosted;
    s.locked = YES;
    SNAnnotation *ann = [SNAnnotation new];
    ann.kind = SNToolMosaic;
    ann.redactStyle = SNRedactFrosted;
    ann.mosaicRect = YES;
    ann.start = view.screen.origin;
    ann.end = CGPointMake(NSMaxX(view.screen), NSMaxY(view.screen));
    ann.redactStrength = .68;
    s.annotations = [NSMutableArray array];
    view.draft = ann; // Enter / pin shortcut before mouse-up.
    view.pixels = CGSizeMake(480, 240);
    NSMutableData *source = [NSMutableData dataWithLength:480 * 240 * 4];
    memset(source.mutableBytes, 255, source.length);
    memset(source.mutableBytes, 0, source.length / 2);
    view.data = source;
    NSMutableData *preview = [NSMutableData dataWithLength:source.length];
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef cg = CGBitmapContextCreate(preview.mutableBytes, 480, 240, 8, 480 * 4, space,
                                            kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
    CGColorSpaceRelease(space);
    CGContextTranslateCTM(cg, 0, 240);
    CGContextScaleCTM(cg, 2, -2);
    NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:cg flipped:YES];
    drawAnnotation(ann, s, view.screen.origin);
    NSGraphicsContext.currentContext = nil;
    CGContextRelease(cg);
    assert(SNPrepareCommit(s));
    assert(!view.draft && s.annotations.lastObject == ann);
    uint8_t *p = preview.mutableBytes;
    for (size_t i = 3; i < preview.length; i += 4)
        p[i] = 255;
    assert([preview isEqualToData:baked]);
    // Pure seamless Gaussian blur: uniform black stays pure 0, uniform white stays pure 255 (no gray fog/veil).
    assert(p[0] <= 1 && p[preview.length - 4] >= 254);
    assert(p[120 * 480 * 4] > 80 && p[120 * 480 * 4] < 210);
    // Screen-locked frosted redaction must stay byte-identical across different box origins/sizes (zero flicker & zero seam).
    SNAnnotation *subAnn = [SNAnnotation new];
    subAnn.kind = SNToolMosaic;
    subAnn.redactStyle = SNRedactFrosted;
    subAnn.mosaicRect = YES;
    subAnn.redactStrength = .68;
    subAnn.start = CGPointMake(view.screen.origin.x + 20, view.screen.origin.y + 16);
    subAnn.end = CGPointMake(view.screen.origin.x + 180, view.screen.origin.y + 100);
    NSMutableData *subBuf = [NSMutableData dataWithLength:source.length];
    CGColorSpaceRef sp2 = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef cg2 = CGBitmapContextCreate(subBuf.mutableBytes, 480, 240, 8, 480 * 4, sp2,
                                             kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
    CGColorSpaceRelease(sp2);
    CGContextTranslateCTM(cg2, 0, 240);
    CGContextScaleCTM(cg2, 2, -2);
    NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:cg2 flipped:YES];
    drawAnnotation(subAnn, s, view.screen.origin);
    NSGraphicsContext.currentContext = nil;
    CGContextRelease(cg2);
    const uint8_t *q = subBuf.bytes;
    size_t overlapOff = (100 * 480 + 160) * 4;
    assert(abs((int)p[overlapOff] - (int)q[overlapOff]) <= 1 &&
           abs((int)p[overlapOff + 1] - (int)q[overlapOff + 1]) <= 1 &&
           abs((int)p[overlapOff + 2] - (int)q[overlapOff + 2]) <= 1);
    [view adjustStrength:.20];
    assert(!ann.cachedRedaction && SNPrepareCommit(s) && ![preview isEqualToData:baked]);
    ann.redactStyle = SNRedactMosaic;
    ann.cachedRedaction = nil;
    assert(SNPrepareCommit(s));
    const uint8_t *m = baked.bytes;
    assert(m[0] == m[1] && m[1] == m[2] && m[0] < 5 && m[baked.length - 4] > 240);
    acceptBake = NO;
    assert(!SNPrepareCommit(s));
    acceptBake = YES;
    s.redoStack = [NSMutableArray array];
    [view undoAnnotation];
    assert(!s.annotations.count && s.redoStack.lastObject == ann);
    [view redoAnnotation];
    assert(!s.redoStack.count && s.annotations.lastObject == ann);
    [view undoAnnotation];
    view.draft = ann;
    [view finishDraft];
    assert(!s.redoStack.count);
    [s.annotations removeAllObjects];
    s.translations = @[@{@"translated_text":@"Hello", @"x":@0.2, @"y":@0.2,
        @"width":@0.4, @"height":@0.3, @"bg":@[@255,@0,@0], @"fg":@[@255,@255,@255]}];
    s.translated = YES;
    baked = nil;
    assert(SNPrepareCommit(s) && baked.length == 480 * 240 * 4);
    const uint8_t *translated = baked.bytes;
    assert(translated[(60*480+100)*4+2] == 255);
    s.selection = CGRectOffset(s.selection,1,0);
    assert(!s.translated && !s.translations);
    SNTextSelection *reader = [SNTextSelection new];
    reader.lines = @[@{@"text":@"abcd",@"x":@0,@"y":@0,@"width":@1,@"height":@0.2},
                     @{@"text":@"efgh",@"x":@0,@"y":@0.5,@"width":@1,@"height":@0.2}];
    CGRect rect = CGRectMake(0,0,100,100);
    [reader press:CGPointMake(25,10) inRect:rect view:view];
    assert([reader.selectedText isEqual:@"abcd"]);
    [reader drag:CGPointMake(50,60) inRect:rect];
    assert([reader.selectedText isEqual:@"bcd\nef"]);
    [reader releaseDrag];

    // Visual-row joining, drag from whitespace, double-click row copy, and SourceOver highlight.
    SNTextSelection *rich = [SNTextSelection new];
    rich.accentColor = SNColorFromHex(@"#C7A96B");
    rich.lines = @[
        @{@"text":@"相存", @"x":@0.05, @"y":@0.10, @"width":@0.35, @"height":@0.20, @"row":@0,
          @"stops":@[@0.0, @0.5, @1.0]},
        @{@"text":@"Sance", @"x":@0.45, @"y":@0.10, @"width":@0.40, @"height":@0.20, @"row":@0,
          @"stops":@[@0.0, @0.2, @0.4, @0.6, @0.8, @1.0]},
        @{@"text":@"v0.1.0", @"x":@0.05, @"y":@0.65, @"width":@0.35, @"height":@0.20, @"row":@1}
    ];
    assert([rich.allText isEqual:@"相存 Sance\nv0.1.0"]);
    // Drag starting in whitespace to the left of row 0 still selects across blocks cleanly.
    CGRect r200 = CGRectMake(0, 0, 200, 100);
    [rich press:CGPointMake(2, 20) inRect:r200 bounds:r200 clickCount:1 view:view];
    [rich drag:CGPointMake(122, 20) inRect:r200];
    assert([rich.selectedText isEqual:@"相存 Sa"]);
    [rich releaseDrag];
    // Double-clicking a block selects the full visual row and triggers onCopied.
    __block NSString *copiedRow = nil;
    rich.onCopied = ^(NSString *txt) { copiedRow = txt; };
    [rich press:CGPointMake(110, 20) inRect:r200 bounds:r200 clickCount:2 view:view];
    assert([rich.selectedText isEqual:@"相存 Sance"]);
    assert([copiedRow isEqual:@"相存 Sance"]);
    // Render over a white canvas and verify translucent SourceOver tint (never opaque bar) + zero unselected boxes.
    NSMutableData *selCanvas = [NSMutableData dataWithLength:200 * 100 * 4];
    memset(selCanvas.mutableBytes, 255, selCanvas.length);
    CGColorSpaceRef spSel = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef cgSel = CGBitmapContextCreate(selCanvas.mutableBytes, 200, 100, 8, 200 * 4, spSel,
                                               kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
    CGColorSpaceRelease(spSel);
    CGContextTranslateCTM(cgSel, 0, 100);
    CGContextScaleCTM(cgSel, 1, -1);
    NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:cgSel flipped:YES];
    [rich draw:r200 bounds:r200];
    NSGraphicsContext.currentContext = nil;
    CGContextRelease(cgSel);
    const uint8_t *sp = selCanvas.bytes;
    // Inside selected row 0 (x=40, y=20): warm translucent tint over white (high brightness, not opaque blue).
    size_t hitOff = (20 * 200 + 40) * 4; // BGRA little-endian
    assert(sp[hitOff + 2] > 220 && sp[hitOff + 1] > 210 && sp[hitOff + 0] > 180 && sp[hitOff + 0] < 245);
    // Inside unselected row 1 (x=30, y=75): completely untouched pure white (no permanent debug boxes!).
    size_t unOff = (75 * 200 + 30) * 4;
    assert(sp[unOff + 2] == 255 && sp[unOff + 1] == 255 && sp[unOff + 0] == 255);
    [rich selectAll:view];
    assert([rich.selectedText isEqual:@"相存 Sance\nv0.1.0"]);
    [rich clearSelection:view];
    assert(!rich.hasSelection && rich.selectedText.length == 0);

    // Occlusion-aware source app attribution (front window, dragged to another app, cross-app, desktop).
    NSArray *wins = @[
        @{@"source_app":@"Terminal", @"rect":SNRect(CGRectMake(200, 0, 200, 200))},
        @{@"source_app":@"Google Chrome", @"rect":SNRect(CGRectMake(0, 0, 300, 200))},
    ];
    assert([SNResolveSource(wins, CGRectMake(210, 10, 180, 180)) isEqual:@"Terminal"]);
    assert([SNResolveSource(wins, CGRectMake(10, 10, 180, 180)) isEqual:@"Google Chrome"]);
    assert([SNResolveSource(wins, CGRectMake(100, 10, 200, 180)) isEqual:@"Google Chrome + Terminal"] ||
           [SNResolveSource(wins, CGRectMake(100, 10, 200, 180)) isEqual:@"Terminal + Google Chrome"]);
    assert(SNResolveSource(wins, CGRectMake(450, 10, 100, 100)) == nil);
}

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        current = [SNCaptureSession new];
        current.ctx = 1;
        NSPanel *panel = [[SNKeyPanel alloc] initWithContentRect:NSMakeRect(100, 100, 240, 120)
            styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        panel.alphaValue = 0;
        testWindows(panel);
        SNOverlay *view = [[SNOverlay alloc] initWithFrame:panel.contentView.bounds];
        panel.contentView = view;
        view.screen = SNFlip(panel.frame);
        view.capture = current;
        view.pixels = CGSizeMake(480, 240);
        view.data = [NSMutableData dataWithLength:480 * 240 * 4];
        current.panels = [NSMutableArray arrayWithObject:panel];
        testHover(view);
        testRedaction(view);
        current.rememberTools = YES;
        current.redactStrength = .32;
        current.activeColor = 3;
        current.mosaicBrush = YES;
        [view preview:YES];
        assert([lastEvent[@"kind"] isEqual:@"preview"] && current.translating);
        NSNumber *token = lastEvent[@"token"];
        [view preview:YES];
        assert(!current.translating);
        id stale = SNCapture(@{@"op":@"captureOverlay", @"session":@0, @"token":token,
            @"result":@{@"translations":@[@{}]}});
        assert(![stale boolValue] && !current.translated);
        [view cancel];
        assert([lastEvent[@"kind"] isEqual:@"cancel"]);
        assert(!view.data && !view.image);
        panel.contentView = view;
        // Cancelling a capture must not overwrite remembered tool defaults.
        assert(lastEvent[@"tools"] == nil);

        current = [SNCaptureSession new];
        current.ctx = 1;
        current.panels = [NSMutableArray arrayWithObject:panel];
        current.annotations = [NSMutableArray array];
        current.locked = YES;
        current.english = YES;
        current.source = @"Terminal";
        view.capture = current;
        view.displayID = @"42";
        view.bar = CGRectMake(0, 0, kBarW, kBarH);
        current.selection = CGRectMake(view.screen.origin.x, view.screen.origin.y, 15, 16);
        assert(view.recordRestriction);
        current.selection = CGRectOffset(view.screen, 1, 0);
        assert(view.recordRestriction);
        current.selection = view.screen;
        current.translated = YES;
        assert(view.recordRestriction);
        current.translated = NO;
        [current.annotations addObject:[SNAnnotation new]];
        assert(view.recordRestriction);
        [current.annotations removeAllObjects];
        assert(!view.recordRestriction && [[view tooltipForAction:12] isEqual:@"Record"]);
        assert([[view tooltipForAction:13] isEqual:@"Cancel Esc"]);
        CGRect record = [view barButtonRect:12];
        CGPoint point = NSMakePoint(NSMidX(record), NSMidY(record));
        assert([view hitAction:point] == 12);
        [view mouseDown:[NSEvent mouseEventWithType:NSEventTypeLeftMouseDown
            location:[view convertPoint:point toView:nil] modifierFlags:0 timestamp:0
            windowNumber:panel.windowNumber context:nil eventNumber:0 clickCount:1 pressure:1]];
        assert(current && current.activeTool == SNToolRecord);
        CGFloat subW = kBarPad * 2 + 58 * 2 + kBarGap;
        view.subBar = CGRectMake(0, kBarH + 6, subW, kSubH);
        CGPoint gifPt = NSMakePoint(kBarPad + 58 + kBarGap + 29, kBarH + 6 + kSubH / 2);
        [view mouseDown:[NSEvent mouseEventWithType:NSEventTypeLeftMouseDown
            location:[view convertPoint:gifPt toView:nil] modifierFlags:0 timestamp:0
            windowNumber:panel.windowNumber context:nil eventNumber:0 clickCount:1 pressure:1]];
        assert(!current && !panel.visible && !view.data && !view.image);
        assert([lastEvent[@"kind"] isEqual:@"record"] && [lastEvent[@"format"] isEqual:@"gif"]);
        assert([lastEvent[@"kind"] isEqual:@"record"] && [lastEvent[@"display_id"] isEqual:@"42"]);
        assert([lastEvent[@"source"] isEqual:@"Terminal"] && CGRectEqualToRect(SNBounds(lastEvent[@"rect"]), view.screen));
        // Committed actions persist remembered tool preferences, while annotation color always stays unified with theme (0).
        current = [SNCaptureSession new];
        current.ctx = 1;
        current.panels = [NSMutableArray arrayWithObject:panel];
        current.rememberTools = YES;
        current.redactStrength = .32;
        current.activeColor = 3;
        current.mosaicBrush = YES;
        [current finish:@{@"kind":@"copy", @"rect":SNRect(view.screen)}];
        assert([lastEvent[@"tools"][@"default_annotation_color"] intValue] == 0);
        assert([lastEvent[@"tools"][@"default_redact_brush"] boolValue]);
        assert([lastEvent[@"tools"][@"default_redact_strength"] doubleValue] == .32);
    }
    return 0;
}
