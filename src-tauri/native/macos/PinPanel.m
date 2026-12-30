#import "SanceNative.h"
#import <QuartzCore/QuartzCore.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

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

// External non-interactive HUD / tooltip pill (never clips on tiny pins).
@interface SNPinHudView : NSView
@property(copy) NSString *text;
@property BOOL mono;
@end

@implementation SNPinHudView
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self)
        _mono = YES;
    return self;
}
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
    [[NSColor colorWithWhite:0.09 alpha:0.94] setFill];
    [pill fill];
    [[NSColor colorWithWhite:1.0 alpha:0.16] setStroke];
    pill.lineWidth = 1;
    [pill stroke];
    NSFont *font = _mono ? [NSFont monospacedSystemFontOfSize:11.5 weight:NSFontWeightMedium]
                         : [NSFont systemFontOfSize:11.0 weight:NSFontWeightMedium];
    NSDictionary *attrs = @{
        NSFontAttributeName : font,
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
@property(strong) CALayer *imageLayer;
@property(copy) NSString *text;
@property(copy) NSArray *color;
@property(copy) NSArray<NSDictionary *> *overlayBlocks;
@property(strong) SNTextSelection *reader;
@property(strong) NSColor *frameColor;
- (void)toggleReader;
- (void)toggleTranslation;
@property BOOL saved, english, hoverPin, hoverBar, through, exporting, copiedFlash, overlayActive, overlayLoading;
@property BOOL dirtyMove, dirtyResize;
@property(strong) NSTimer *hudTimer, *hideBarTimer, *flashTimer, *syncTimer, *opacityTimer;
@property(strong) SNKeyPanel *toolbarPanel;
@property(strong) SNPinToolbarView *toolbarView;
@property(strong) SNKeyPanel *hudPanel;
@property(strong) SNPinHudView *hudView;
@property(strong) SNKeyPanel *tipPanel;
@property(strong) SNPinHudView *tipView;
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
- (void)showTooltip:(NSString *)text forButtonRect:(CGRect)btnRect;
- (void)hideTooltip;
- (void)showToolbar;
- (void)scheduleHideToolbar;
- (void)hideToolbarNow;
- (void)cleanupAuxPanels;
- (void)flushGeometrySync;
- (void)syncLayers;
- (void)saveCurrentPng;
@end

static const CGFloat kPinBarCell = 30.0;
static const CGFloat kPinBarPad = 4.0;
static const CGFloat kPinBarH = 34.0;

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
- (NSArray<NSNumber *> *)visibleActions {
    return _pinView.image ? @[ @0, @1, @2, @3, @4, @5 ] : @[ @0, @1, @4, @5 ];
}
- (CGFloat)preferredWidth {
    return kPinBarPad * 2 + (CGFloat)self.visibleActions.count * kPinBarCell;
}
- (CGRect)buttonRect:(NSInteger)slot {
    return NSMakeRect(kPinBarPad + slot * kPinBarCell, 3.0, kPinBarCell, kPinBarH - 6.0);
}
- (NSInteger)hitButton:(CGPoint)p {
    NSInteger count = (NSInteger)self.visibleActions.count;
    for (NSInteger i = 0; i < count; i++) {
        if (NSPointInRect(p, [self buttonRect:i]))
            return i;
    }
    return -1;
}
- (NSString *)tooltipForAction:(NSInteger)action {
    SNPinView *pin = _pinView;
    BOOL en = pin.english;
    switch (action) {
    case 0:
        return en ? @"Drag out file" : @"拖出文件";
    case 1:
        return pin.saved ? (en ? @"Unkeep" : @"取消保留") : (en ? @"Keep" : @"保留");
    case 2:
        return pin.reader ? (en ? @"Exit text selection" : @"关闭划字") : (en ? @"Select text" : @"划字复制");
    case 3:
        return (pin.overlayActive || pin.overlayLoading) ? (en ? @"Show original" : @"取消翻译")
                                                         : (en ? @"Translate" : @"翻译");
    case 4:
        if (pin.reader) {
            if ([pin.reader hasSelection])
                return en ? @"Copy selected text" : @"复制选中文字";
            return en ? @"Copy all text" : @"复制全部文字";
        }
        return en ? @"Copy" : @"复制";
    default:
        return en ? @"More" : @"更多操作";
    }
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
    [_pinView hideTooltip];
    self.needsDisplay = YES;
    [_pinView scheduleHideToolbar];
}
- (void)mouseMoved:(NSEvent *)e {
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    NSInteger idx = [self hitButton:p];
    if (idx != _hoveredBtn) {
        _hoveredBtn = idx;
        self.needsDisplay = YES;
        if (idx >= 0) {
            NSInteger action = self.visibleActions[idx].integerValue;
            [_pinView showTooltip:[self tooltipForAction:action] forButtonRect:[self buttonRect:idx]];
        } else {
            [_pinView hideTooltip];
        }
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
    [pin hideTooltip];
    [pin.window makeKeyAndOrderFront:nil];
    [pin.window makeFirstResponder:pin];
    _grip = NO;
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    NSInteger slot = [self hitButton:p];
    if (slot < 0)
        return;
    NSInteger action = self.visibleActions[slot].integerValue;
    switch (action) {
    case 0:
        _grip = YES;
        break;
    case 1:
        pin.saved = !pin.saved;
        self.needsDisplay = YES;
        [pin emit:@"keep" value:@(pin.saved)];
        break;
    case 2:
        [pin toggleReader];
        break;
    case 3:
        [pin toggleTranslation];
        break;
    case 4:
        [pin flashCopy];
        if (pin.reader) {
            if ([pin.reader hasSelection])
                [pin.reader copySelection:pin];
            else
                [pin.reader copyAll:pin];
        } else if (pin.overlayActive && pin.overlayBlocks.count)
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
                                                       xRadius:8
                                                       yRadius:8];
    [[NSColor colorWithWhite:0.09 alpha:0.94] setFill];
    [bg fill];
    [[NSColor colorWithWhite:1.0 alpha:0.16] setStroke];
    bg.lineWidth = 1;
    [bg stroke];

    NSArray<NSNumber *> *actions = self.visibleActions;
    NSArray<NSString *> *icons = @[
        @"square.and.arrow.up",
        pin.saved ? @"bookmark.fill" : @"bookmark",
        @"text.viewfinder",
        @"translate",
        pin.copiedFlash ? @"checkmark" : @"doc.on.doc",
        @"ellipsis",
    ];
    for (NSInteger slot = 0; slot < (NSInteger)actions.count; slot++) {
        NSInteger action = actions[slot].integerValue;
        CGRect btn = [self buttonRect:slot];
        if (_hoveredBtn == slot) {
            [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
            [[NSBezierPath bezierPathWithRoundedRect:btn xRadius:5 yRadius:5] fill];
        }
        NSColor *tint =
            (action == 2 && pin.reader) || (action == 1 && pin.saved) ||
                    (action == 3 && (pin.overlayActive || pin.overlayLoading)) ||
                    (action == 4 && pin.copiedFlash)
                ? pin.frameColor
                : [NSColor colorWithWhite:1.0 alpha:0.94];
        drawSymbolTintedPin(icons[action], btn, 13.0, tint);
    }
}
@end

@implementation SNPinView
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.wantsLayer = YES;
        self.layerContentsRedrawPolicy = NSViewLayerContentsRedrawOnSetNeedsDisplay;
        _imageLayer = [CALayer layer];
        _imageLayer.contentsGravity = kCAGravityResize;
        _imageLayer.magnificationFilter = kCAFilterLinear;
        _imageLayer.minificationFilter = kCAFilterTrilinear;
        _imageLayer.zPosition = -1;
        [self.layer addSublayer:_imageLayer];
    }
    return self;
}
- (void)dealloc {
    [_hudTimer invalidate];
    [_hideBarTimer invalidate];
    [_flashTimer invalidate];
    [_syncTimer invalidate];
    [_opacityTimer invalidate];
}
- (void)layout {
    [super layout];
    [self syncLayers];
}
- (void)syncLayers {
    BOOL useGpuLayer = (_image != nil) && !_exporting && !_reader && !(_overlayActive && _overlayBlocks.count);
    BOOL active = !_through && (_hoverPin || _hoverBar);
    NSColor *border = _through ? [NSColor.separatorColor colorWithAlphaComponent:0.45]
                               : (active ? [_frameColor colorWithAlphaComponent:0.85]
                                         : [NSColor.separatorColor colorWithAlphaComponent:0.95]);
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    _imageLayer.hidden = !useGpuLayer;
    _imageLayer.frame = self.bounds;
    self.layer.borderWidth = _exporting ? 0.0 : 1.0;
    self.layer.borderColor = border.CGColor;
    [CATransaction commit];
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
- (void)ensureToolbar {
    if (_toolbarPanel)
        return;
    SNPinToolbarView *v = [[SNPinToolbarView alloc] initWithFrame:NSMakeRect(0, 0, 128, kPinBarH)];
    v.pinView = self;
    CGFloat barW = v.preferredWidth;
    v.frame = NSMakeRect(0, 0, barW, kPinBarH);
    SNKeyPanel *p = [[SNKeyPanel alloc]
        initWithContentRect:NSMakeRect(0, 0, barW, kPinBarH)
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
    p.contentView = v;
    _toolbarPanel = p;
    _toolbarView = v;
}
- (void)repositionToolbar {
    if (!_toolbarPanel || !self.window)
        return;
    CGFloat barW = _toolbarView.preferredWidth;
    CGRect pf = self.window.frame;
    CGRect work = screenForRect(pf).visibleFrame;
    CGFloat x = MAX(NSMinX(work) + 4, MIN(NSMidX(pf) - barW / 2.0, NSMaxX(work) - barW - 4));
    // Prefer 6pt above the pin; fall back to 6pt below if near the menu bar.
    CGFloat y = NSMaxY(pf) + 6.0;
    if (y + kPinBarH > NSMaxY(work) - 2.0)
        y = NSMinY(pf) - kPinBarH - 6.0;
    y = MAX(NSMinY(work) + 4, MIN(y, NSMaxY(work) - kPinBarH - 2));
    [_toolbarPanel setFrame:NSMakeRect(round(x), round(y), barW, kPinBarH) display:YES];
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
    [self syncLayers];
}
- (void)showTooltip:(NSString *)text forButtonRect:(CGRect)btnRect {
    if (!text.length || !_toolbarPanel || !_toolbarPanel.isVisible)
        return;
    if (!_tipPanel) {
        SNKeyPanel *p = [[SNKeyPanel alloc]
            initWithContentRect:NSMakeRect(0, 0, 72, 22)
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
        SNPinHudView *v = [[SNPinHudView alloc] initWithFrame:NSMakeRect(0, 0, 72, 22)];
        v.mono = NO;
        p.contentView = v;
        _tipPanel = p;
        _tipView = v;
    }
    NSDictionary *attrs = @{
        NSFontAttributeName : [NSFont systemFontOfSize:11.0 weight:NSFontWeightMedium]
    };
    CGFloat pw = ceil([text sizeWithAttributes:attrs].width) + 16.0;
    CGFloat ph = 22.0;
    CGRect bf = _toolbarPanel.frame;
    CGRect work = screenForRect(bf).visibleFrame;
    CGFloat anchorX = bf.origin.x + NSMidX(btnRect);
    CGFloat x = MAX(NSMinX(work) + 4, MIN(anchorX - pw / 2.0, NSMaxX(work) - pw - 4));
    CGFloat y = NSMaxY(bf) + 4.0;
    if (y + ph > NSMaxY(work) - 2.0)
        y = NSMinY(bf) - ph - 4.0;
    y = MAX(NSMinY(work) + 4, MIN(y, NSMaxY(work) - ph - 2));
    _tipView.text = text;
    [_tipPanel setFrame:NSMakeRect(round(x), round(y), pw, ph) display:NO];
    _tipView.needsDisplay = YES;
    if (!_tipPanel.isVisible)
        [_tipPanel orderFrontRegardless];
}
- (void)hideTooltip {
    [_tipPanel orderOut:nil];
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
                                                        [strong hideTooltip];
                                                        [strong.toolbarPanel orderOut:nil];
                                                        [strong syncLayers];
                                                      }];
}
- (void)hideToolbarNow {
    [_hideBarTimer invalidate];
    _hideBarTimer = nil;
    _hoverBar = NO;
    [self hideTooltip];
    [_toolbarPanel orderOut:nil];
    [self syncLayers];
}
- (void)cleanupAuxPanels {
    [self flushOpacity];
    [self flushGeometrySync];
    [_hudTimer invalidate];
    _hudTimer = nil;
    [_hideBarTimer invalidate];
    _hideBarTimer = nil;
    [_flashTimer invalidate];
    _flashTimer = nil;
    [_syncTimer invalidate];
    _syncTimer = nil;
    [_tipPanel orderOut:nil];
    _tipPanel = nil;
    _tipView = nil;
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
    [_hudPanel setFrame:NSMakeRect(round(x), round(y), pw, ph) display:NO];
    _hudView.needsDisplay = YES;
    if (!_hudPanel.isVisible)
        [_hudPanel orderFrontRegardless];

    [_hudTimer invalidate];
    __weak SNPinView *weakSelf = self;
    if (_overlayLoading && !_reader) return;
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
    if (_reader && [_reader hover:CGPointMake(-1e6, -1e6) inRect:self.bounds bounds:self.bounds])
        self.needsDisplay = YES;
    [self scheduleHideToolbar];
}
- (void)mouseMoved:(NSEvent *)e {
    if (!_reader)
        return;
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    if ([_reader hover:p inRect:self.bounds bounds:self.bounds])
        self.needsDisplay = YES;
    if ([_reader hitButton:p inRect:self.bounds bounds:self.bounds] >= 0)
        [NSCursor.pointingHandCursor set];
    else
        [NSCursor.IBeamCursor set];
}
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    CGRect r = self.bounds;
    [self syncLayers];
    if (_image) {
        if (!_imageLayer.hidden)
            return;
        [_image drawInRect:r
                  fromRect:NSZeroRect
                 operation:NSCompositingOperationSourceOver
                  fraction:1
            respectFlipped:YES
                     hints:nil];
        if (_reader && !_exporting)
            [_reader draw:r bounds:r];
        else if (_overlayActive && _overlayBlocks.count)
            SNDrawTranslations(_overlayBlocks, r);
    } else {
        [NSColor.textBackgroundColor setFill];
        NSRectFill(r);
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
}
- (void)flushOpacity {
    if (!_opacityTimer)
        return;
    [_opacityTimer invalidate];
    _opacityTimer = nil;
    if (self.window)
        [self emit:@"opacity" value:@(self.window.alphaValue)];
}
- (void)emit:(NSString *)kind value:(id)value {
    if ([kind isEqual:@"close"])
        [self flushOpacity];
    SNEmit(_ctx, @{@"kind" : kind, @"value" : value ?: NSNull.null});
}
- (void)moved {
    CGRect r = SNFlip(self.window.frame);
    SNEmit(_ctx, @{@"kind" : @"move", @"x" : @(r.origin.x), @"y" : @(r.origin.y)});
}
- (void)scheduleGeometrySyncMove:(BOOL)move resize:(BOOL)resize {
    if (move)
        _dirtyMove = YES;
    if (resize)
        _dirtyResize = YES;
    [_syncTimer invalidate];
    __weak SNPinView *weakSelf = self;
    _syncTimer = [NSTimer scheduledTimerWithTimeInterval:0.12
                                                 repeats:NO
                                                   block:^(NSTimer *t) {
                                                     (void)t;
                                                     [weakSelf flushGeometrySync];
                                                   }];
}
- (void)flushGeometrySync {
    [_syncTimer invalidate];
    _syncTimer = nil;
    if (!self.window)
        return;
    if (_dirtyResize) {
        _dirtyResize = NO;
        [self emit:@"resize" value:@(_zoom)];
    }
    if (_dirtyMove) {
        _dirtyMove = NO;
        [self moved];
    }
}
- (void)scale:(double)value around:(CGPoint)point {
    double old = _zoom;
    _zoom = MAX(.2, MIN(8, value));
    if (fabs(_zoom - old) < 0.0005)
        return;
    [self hideToolbarNow];
    CGRect f = self.window.frame;
    f.origin.x = point.x + (f.origin.x - point.x) * _zoom / old;
    f.origin.y = point.y + (f.origin.y - point.y) * _zoom / old;
    f.size = CGSizeMake(_base.width * _zoom, _base.height * _zoom);
    BOOL needsCpuRedraw = _imageLayer.hidden || !_image;
    [self.window setFrame:f display:needsCpuRedraw animate:NO];
    [self showHud:[NSString stringWithFormat:@"%.0f%%", _zoom * 100.0]];
    [self scheduleGeometrySyncMove:YES resize:YES];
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
- (void)toggleTranslation {
    if (!_image) return;
    if (_reader) [self toggleReader];
    [self emit:@"translate" value:nil];
}
- (void)toggleReader {
    if (!_image) return;
    if (_reader) {
        _reader = nil;
    } else {
        SNTextSelection *reader = [SNTextSelection new];
        reader.english = _english;
        reader.accentColor = _frameColor;
        __weak SNPinView *weakSelf = self;
        reader.onCopied = ^(NSString *text) {
            SNPinView *strong = weakSelf;
            if (!strong)
                return;
            NSString *msg = strong.english
                                ? [NSString stringWithFormat:@"Copied %lu chars", (unsigned long)text.length]
                                : [NSString stringWithFormat:@"已复制 %lu 字", (unsigned long)text.length];
            [strong showHud:msg];
        };
        _reader = reader;
    }
    [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self];
    [self.window invalidateCursorRectsForView:self];
    [self syncLayers];
    self.needsDisplay = _toolbarView.needsDisplay = YES;
    if (!_reader) {
        [NSCursor.arrowCursor set];
        return;
    }
    if (_overlayActive || _overlayLoading)
        [self emit:@"translate" value:nil];
    SNTextSelection *reader = _reader;
    CGImageRef image = CGImageRetain([_image CGImageForProposedRect:NULL context:nil hints:nil]);
    if (!image) return;
    [self showHud:_english ? @"Recognizing…" : @"识别中…"];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
        NSDictionary *result = SNRecognizeImage(image, nil);
        CGImageRelease(image);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.reader != reader || !self.window.isVisible) return;
            reader.lines = result[@"blocks"];
            reader.codes = result[@"codes"];
            if (!reader.lines.count && !reader.codes.count)
                [self showHud:self.english ? @"No text found" : @"未识别到文字"];
            else
                [self.hudPanel orderOut:nil];
            self.needsDisplay = YES;
        });
    });
}
- (void)resetCursorRects {
    [super resetCursorRects];
    if (_reader) [self addCursorRect:self.bounds cursor:NSCursor.IBeamCursor];
}
- (void)keyDown:(NSEvent *)e {
    NSString *k = e.charactersIgnoringModifiers.lowercaseString;
    BOOL cmd = (e.modifierFlags & NSEventModifierFlagCommand) != 0;
    BOOL shift = (e.modifierFlags & NSEventModifierFlagShift) != 0;
    if (_reader && e.keyCode == 53) {
        if ([_reader hasSelection])
            [_reader clearSelection:self];
        else
            [self toggleReader];
    } else if (_reader && cmd && [k isEqual:@"a"]) {
        [_reader selectAll:self];
    } else if (_reader && cmd && [k isEqual:@"c"]) {
        if ([_reader hasSelection])
            [_reader copySelection:self];
        else
            [_reader copyAll:self];
    } else if (_reader && (e.keyCode == 36 || e.keyCode == 76)) {
        if ([_reader hasSelection])
            [_reader copySelection:self];
        else
            [_reader copyAll:self];
    } else if (e.keyCode == 53) {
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
        if (_overlayActive && _overlayBlocks.count) [self saveCurrentPng];
        else [self emit:@"save" value:nil];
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
        if ([k isEqual:@"c"] || [k isEqual:@"s"] || [k isEqual:@"r"] || (_reader && [k isEqual:@"a"])) {
            [self keyDown:e];
            return YES;
        }
    }
    return [super performKeyEquivalent:e];
}
- (void)flagsChanged:(NSEvent *)e {
    if (!(e.modifierFlags & NSEventModifierFlagOption))
        [self flushOpacity];
    [super flagsChanged:e];
}
- (void)scrollWheel:(NSEvent *)e {
    double delta = e.scrollingDeltaY * (e.hasPreciseScrollingDeltas ? .004 : .06);
    if (e.modifierFlags & NSEventModifierFlagOption) {
        self.window.alphaValue = MAX(.15, MIN(1, self.window.alphaValue + delta));
        [self showHud:[NSString stringWithFormat:@"◐ %.0f%%", self.window.alphaValue * 100.0]];
        if (!_opacityTimer) {
            __weak SNPinView *weakSelf = self;
            _opacityTimer = [NSTimer timerWithTimeInterval:0.1 repeats:NO block:^(NSTimer *timer) {
                (void)timer;
                [weakSelf flushOpacity];
            }];
            [NSRunLoop.mainRunLoop addTimer:_opacityTimer forMode:NSRunLoopCommonModes];
        }
        if (e.phase & (NSEventPhaseEnded | NSEventPhaseCancelled))
            [self flushOpacity];
    } else {
        [self flushOpacity];
        [self scale:_zoom * exp(delta) around:NSEvent.mouseLocation];
    }
}
- (void)menuAction:(NSMenuItem *)item {
    switch (item.tag) {
    case 10:
        [self toggleTranslation];
        return;
    case 11:
        [self toggleReader];
        return;
    case 12:
        [_reader copySelection:self];
        return;
    case 13:
        [_reader copyAll:self];
        return;
    case 14:
        [_reader selectAll:self];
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
        _through = YES;
        _hoverPin = NO;
        _hoverBar = NO;
        self.window.ignoresMouseEvents = YES;
        [self hideToolbarNow];
        [self emit:@"through" value:@YES];
        return;
    case 4:
        if (_overlayActive && _overlayBlocks.count) [self saveCurrentPng];
        else [self emit:@"save" value:nil];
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
        NSString *ocrTitle = _reader ? (_english ? @"Exit text selection" : @"退出划字")
                                     : (_english ? @"Select text" : @"划字复制");
        NSMenuItem *oItem = [menu addItemWithTitle:ocrTitle action:@selector(menuAction:) keyEquivalent:@""];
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
    if (_reader) {
        NSMenu *menu = [NSMenu new];
        menu.autoenablesItems = NO;
        if ([_reader hasSelection]) {
            NSMenuItem *c = [menu addItemWithTitle:_english ? @"Copy selected text" : @"复制选中文字"
                                            action:@selector(menuAction:)
                                     keyEquivalent:@""];
            c.target = self;
            c.tag = 12;
        }
        if (_reader.lines.count) {
            NSMenuItem *all = [menu addItemWithTitle:_english ? @"Copy all text" : @"复制全部文字"
                                              action:@selector(menuAction:)
                                       keyEquivalent:@""];
            all.target = self;
            all.tag = 13;
            NSMenuItem *sel = [menu addItemWithTitle:_english ? @"Select all" : @"全选"
                                              action:@selector(menuAction:)
                                       keyEquivalent:@""];
            sel.target = self;
            sel.tag = 14;
            [menu addItem:[NSMenuItem separatorItem]];
        }
        NSMenuItem *exitItem = [menu addItemWithTitle:_english ? @"Exit text selection" : @"退出划字"
                                               action:@selector(menuAction:)
                                        keyEquivalent:@""];
        exitItem.target = self;
        exitItem.tag = 11;
        [NSMenu popUpContextMenu:menu withEvent:e forView:self];
        return;
    }
    [self more:e fromView:self];
}
- (void)mouseDown:(NSEvent *)e {
    [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self];
    if (_reader) {
        [_reader press:[self convertPoint:e.locationInWindow fromView:nil]
                inRect:self.bounds
                bounds:self.bounds
            clickCount:e.clickCount
                  view:self];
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
- (NSData *)snapshotPng {
    NSBitmapImageRep *rep;
    if (_image && !(_overlayActive && _overlayBlocks.count)) {
        CGImageRef cg = [_image CGImageForProposedRect:NULL context:nil hints:nil];
        if (!cg)
            return nil;
        rep = [[NSBitmapImageRep alloc] initWithCGImage:cg];
    } else {
        _exporting = YES;
        [self syncLayers];
        rep = [self bitmapImageRepForCachingDisplayInRect:self.bounds];
        [self cacheDisplayInRect:self.bounds toBitmapImageRep:rep];
        _exporting = NO;
        [self syncLayers];
        self.needsDisplay = YES;
    }
    return [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
}
- (void)saveCurrentPng {
    NSData *png = [self snapshotPng];
    if (!png.length) return;
    NSSavePanel *panel = NSSavePanel.savePanel;
    panel.allowedContentTypes = @[ UTTypePNG ];
    panel.nameFieldStringValue = @"Sance";
    if ([panel runModal] == NSModalResponseOK)
        [png writeToURL:panel.URL options:NSDataWritingAtomic error:nil];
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
    if (_reader) {
        [_reader drag:[self convertPoint:e.locationInWindow fromView:nil] inRect:self.bounds];
        self.needsDisplay = YES;
        return;
    }
    if (isnan(_start.x))
        return;
    [self hideToolbarNow];
    CGPoint p = NSEvent.mouseLocation;
    [self.window setFrameOrigin:CGPointMake(_origin.x + p.x - _start.x, _origin.y + p.y - _start.y)];
    [self scheduleGeometrySyncMove:YES resize:NO];
}
- (void)mouseUp:(NSEvent *)e {
    if (_reader) {
        [_reader releaseDrag];
        CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
        [_reader hover:p inRect:self.bounds bounds:self.bounds];
        if ([_reader hitButton:p inRect:self.bounds bounds:self.bounds] >= 0)
            [NSCursor.pointingHandCursor set];
        else
            [NSCursor.IBeamCursor set];
        self.needsDisplay = YES;
        return;
    }
    if (_dirtyMove)
        [self flushGeometrySync];
}
- (BOOL)loadImage:(NSDictionary *)a bytes:(NSData *)bytes {
    CGImageRef cg = SNImage(a, bytes);
    if (!cg)
        return NO;
    _image = [[NSImage alloc] initWithCGImage:cg size:NSZeroSize];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    _imageLayer.contents = (__bridge id)cg;
    [CATransaction commit];
    CGImageRelease(cg);
    [self syncLayers];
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
        _through = [a[@"through"] boolValue];
        panel.ignoresMouseEvents = _through;
        _hoverPin = NO;
        _hoverBar = NO;
        if (panel.ignoresMouseEvents)
            [self hideToolbarNow];
    }
    if (SNValue(a[@"transform"]))
        _transform = [a[@"transform"] mutableCopy];
    BOOL visible = NO;
    for (NSScreen *screen in NSScreen.screens) {
        CGRect inter = NSIntersectionRect(r, screen.visibleFrame);
        if (inter.size.width >= 32.0 && inter.size.height >= 32.0) { visible = YES; break; }
    }
    if (!visible) {
        CGRect work = (NSScreen.mainScreen ?: NSScreen.screens.firstObject).visibleFrame;
        r.origin.x = MAX(NSMinX(work), MIN(r.origin.x, NSMaxX(work) - r.size.width));
        r.origin.y = MAX(NSMinY(work), MIN(r.origin.y, NSMaxY(work) - r.size.height));
    }
    [panel setFrame:SNFlip(r) display:YES];
    if (!visible) [self moved];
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
    if ([op isEqual:@"pinTheme"]) {
        NSColor *color = SNColorFromHex(a[@"frame_color"]);
        for (NSPanel *pin in pins.allValues) {
            SNPinView *content = (SNPinView *)pin.contentView;
            content.frameColor = color;
            content.reader.accentColor = color;
            [content syncLayers];
            content.needsDisplay = content.toolbarView.needsDisplay = YES;
        }
        return @YES;
    }
    SNKeyPanel *panel = pins[key];
    SNPinView *view = (SNPinView *)panel.contentView;
    uint64_t generation = [a[@"generation"] unsignedLongLongValue];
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
        panel.acceptsMouseMovedEvents = YES;
        panel.hidesOnDeactivate = NO;
        panel.hasShadow = NO;
        panel.animationBehavior = NSWindowAnimationBehaviorNone;
        panel.level = NSFloatingWindowLevel;
        panel.identifier = @"SancePin";
        panel.collectionBehavior =
            NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
        view = [[SNPinView alloc] initWithFrame:panel.contentView.bounds];
        view.frameColor = SNColorFromHex(a[@"frame_color"]);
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
        view.reader = nil;
        [view emit:@"closed" value:nil];
    } else if ([op isEqual:@"pinFront"])
        [panel orderFrontRegardless];
    else if ([op isEqual:@"pinOverlay"]) {
        BOOL wasLoading = view.overlayLoading;
        id blocks = SNValue(a[@"blocks"]);
        if ([blocks isKindOfClass:NSArray.class])
            view.overlayBlocks = blocks;
        if (SNValue(a[@"active"]))
            view.overlayActive = [a[@"active"] boolValue];
        if (SNValue(a[@"loading"]))
            view.overlayLoading = [a[@"loading"] boolValue];
        if (view.overlayLoading)
            [view showHud:view.english ? @"Translating…" : @"翻译中…"];
        else if (wasLoading) {
            [view.hudPanel orderOut:nil];
            if ([blocks isKindOfClass:NSArray.class] && ![blocks count])
                [view showHud:view.english ? @"Translation unavailable" : @"暂无译文"];
        }
        [view syncLayers];
        view.needsDisplay = YES;
        view.toolbarView.needsDisplay = YES;
    } else {
        if ([op isEqual:@"pinImage"] && ![view loadImage:a bytes:bytes])
            return SNError(@"invalid_image");
        if ([op isEqual:@"pinImage"]) {
            view.reader = nil;
            [panel invalidateCursorRectsForView:view];
            [view.hudPanel orderOut:nil];
            view.toolbarView.needsDisplay = YES;
            view.overlayBlocks = nil;
            view.overlayActive = NO;
            view.overlayLoading = NO;
            [view syncLayers];
        }
        [view layoutPin:a];
    }
    return @YES;
}
