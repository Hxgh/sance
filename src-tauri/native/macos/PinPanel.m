#import "SanceNative.h"

@interface SNPinView : NSView <NSDraggingSource>
@property uint64_t ctx, generation;
@property(strong) NSImage *image;
@property(copy) NSString *text;
@property(copy) NSArray *color;
@property BOOL saved, english, hover, grip;
@property CGSize base;
@property CGFloat zoom;
@property CGPoint start, origin;
@property(strong) NSTrackingArea *tracking;
@property(strong) NSMutableDictionary *transform;
@end

@implementation SNPinView
- (BOOL)isFlipped {
    return YES;
}
- (BOOL)acceptsFirstResponder {
    return YES;
}
- (BOOL)acceptsFirstMouse:(NSEvent *)e {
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
- (void)mouseEntered:(NSEvent *)e {
    self.hover = YES;
    self.needsDisplay = YES;
}
- (void)mouseExited:(NSEvent *)e {
    self.hover = NO;
    self.needsDisplay = YES;
}
- (CGFloat)cell {
    return MIN(50, NSWidth(self.bounds) / 6);
}
- (void)drawRect:(NSRect)dirty {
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
        if (_color) {
            int red = [_color[0] intValue], green = [_color[1] intValue], blue = [_color[2] intValue];
            [[NSColor colorWithSRGBRed:red / 255.
                                 green:green / 255.
                                  blue:blue / 255.
                                 alpha:[_color[3] doubleValue] / 255] setFill];
            CGFloat h = MIN(NSHeight(r) * .6, 52 * _zoom);
            NSRectFill(NSMakeRect(0, 0, NSWidth(r), NSHeight(r) - h));
            r.origin.y = NSHeight(r) - h;
            r.size.height = h;
            value = [NSString
                stringWithFormat:@"#%02X%02X%02X\nrgb(%d, %d, %d)", red, green, blue, red, green, blue];
        }
        [value drawInRect:NSInsetRect(r, 8 * _zoom, 6 * _zoom)
            withAttributes:@{
                NSFontAttributeName : [NSFont monospacedSystemFontOfSize:13 * _zoom
                                                                  weight:NSFontWeightRegular],
                NSForegroundColorAttributeName : NSColor.textColor
            }];
    }
    if (!_hover)
        return;
    NSArray *labels = _english ? @[ @"⠿", @"Keep", @"OCR", @"Trans.", @"Copy", @"⋯" ]
                               : @[ @"⠿", @"保留", @"OCR", @"翻译", @"复制", @"⋯" ];
    CGFloat cell = self.cell;
    [NSColor.windowBackgroundColor setFill];
    NSRectFill(NSMakeRect(0, 0, 6 * cell, 28));
    for (int i = 0; i < 6; i++) {
        NSDictionary *attrs = @{
            NSForegroundColorAttributeName : i == 1 && _saved ? NSColor.controlAccentColor
                                                              : NSColor.labelColor,
            NSFontAttributeName : [NSFont systemFontOfSize:MIN(12, cell / 3.5) weight:NSFontWeightMedium]
        };
        CGSize size = [labels[i] sizeWithAttributes:attrs];
        [labels[i] drawAtPoint:CGPointMake((i + .5) * cell - size.width / 2, 14 - size.height / 2)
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
    [self emit:@"resize" value:@(_zoom)];
    [self moved];
}
- (void)resetSize {
    [self scale:1 around:CGPointMake(NSMinX(self.window.frame), NSMaxY(self.window.frame))];
}
- (void)keyDown:(NSEvent *)e {
    if ([e.charactersIgnoringModifiers isEqual:@"0"])
        [self resetSize];
    else
        [super keyDown:e];
}
- (void)scrollWheel:(NSEvent *)e {
    double delta = e.scrollingDeltaY * (e.hasPreciseScrollingDeltas ? .004 : .06);
    if (e.modifierFlags & NSEventModifierFlagOption) {
        self.window.alphaValue = MAX(.15, MIN(1, self.window.alphaValue + delta));
        [self emit:@"opacity" value:@(self.window.alphaValue)];
    } else
        [self scale:_zoom * exp(delta) around:NSEvent.mouseLocation];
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
    NSArray *items=_english?@[@"Rotate 90°",@"Flip horizontally",@"Flip vertically",@"Click through",@"Save as PNG",@"Actual size",@"Close"]:@[@"旋转 90°",@"水平翻转",@"垂直翻转",@"鼠标穿透",@"另存为 PNG",@"还原大小",@"关闭"];
    for (NSInteger i = 0; i < 7; i++) {
        NSMenuItem *item = [menu addItemWithTitle:items[i] action:@selector(menuAction:) keyEquivalent:@""];
        item.target = self;
        item.tag = i;
        item.enabled = i >= 3 || _image != nil;
    }
    [NSMenu popUpContextMenu:menu withEvent:e forView:self];
}

- (void)mouseDown:(NSEvent *)e {
    [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self];
    _grip = NO;
    if (e.clickCount == 2) {
        [self emit:@"close" value:nil];
        return;
    }
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    if (_hover && p.y < 28 && p.x < 6 * self.cell) {
        switch ((int)(p.x / self.cell)) {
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
            [self emit:@"copy" value:nil];
            break;
        default:
            [self more:e];
            break;
        }
        _start = CGPointMake(NAN, NAN);
        return;
    }
    _start = NSEvent.mouseLocation;
    _origin = self.window.frame.origin;
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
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
        _hover = NO;
        rep = [self bitmapImageRepForCachingDisplayInRect:self.bounds];
        [self cacheDisplayInRect:self.bounds toBitmapImageRep:rep];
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
