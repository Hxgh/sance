#import "SanceNative.h"
#import <QuartzCore/QuartzCore.h>

@interface SNInspectorRoot : NSView
@end
@implementation SNInspectorRoot
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    CGRect r = self.bounds;
    NSBezierPath *bg = [NSBezierPath bezierPathWithRoundedRect:r xRadius:10 yRadius:10];
    [NSColor.windowBackgroundColor setFill];
    [bg fill];
    [NSColor.separatorColor setStroke];
    NSBezierPath *border =
        [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(r, 0.5, 0.5) xRadius:9.5 yRadius:9.5];
    border.lineWidth = 1.0;
    [border stroke];
    // Header divider line.
    [NSColor.separatorColor setFill];
    NSRectFill(NSMakeRect(1, NSHeight(r) - 37, NSWidth(r) - 2, 1));
}
- (void)mouseDown:(NSEvent *)e {
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    if (p.y >= NSHeight(self.bounds) - 37) {
        [self.window performWindowDragWithEvent:e];
        return;
    }
    [super mouseDown:e];
}
@end

@interface SNInspectorPanel : SNKeyPanel
@property uint64_t ctx;
@property(copy) NSDictionary *payload;
@property(strong) NSPopUpButton *codes;
@property(strong) NSButton *openButton;
@property BOOL retry;
@end
static SNInspectorPanel *inspector;

@implementation SNInspectorPanel
- (NSButton *)iconButton:(NSString *)symbol
                 tooltip:(NSString *)tip
                   frame:(CGRect)frame
                  action:(SEL)selector {
    NSButton *b = [NSButton buttonWithTitle:@"" target:self action:selector];
    b.frame = frame;
    b.bordered = NO;
    b.wantsLayer = YES;
    b.layer.cornerRadius = 6;
    b.toolTip = tip;
    NSImage *img = SNSymbol(symbol, 13, NSFontWeightMedium);
    if (!img && [symbol isEqual:@"translate"])
        img = SNSymbol(@"globe", 13, NSFontWeightMedium);
    b.image = img;
    b.imagePosition = NSImageOnly;
    b.contentTintColor = NSColor.labelColor;
    [self.contentView addSubview:b];
    return b;
}
- (void)text:(NSString *)value placeholder:(NSString *)placeholder frame:(CGRect)frame {
    NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:frame];
    scroll.hasVerticalScroller = YES;
    scroll.autohidesScrollers = YES;
    scroll.drawsBackground = YES;
    scroll.backgroundColor = NSColor.textBackgroundColor;
    scroll.wantsLayer = YES;
    scroll.layer.cornerRadius = 7;
    scroll.layer.borderWidth = 1;
    scroll.layer.borderColor = NSColor.separatorColor.CGColor;
    NSTextView *view =
        [[NSTextView alloc] initWithFrame:NSMakeRect(0, 0, frame.size.width, frame.size.height)];
    view.editable = NO;
    view.selectable = YES;
    view.drawsBackground = NO;
    view.textContainerInset = NSMakeSize(6, 7);
    view.font = [NSFont systemFontOfSize:13];
    BOOL empty = !value.length;
    view.string = empty ? (placeholder ?: @"") : value;
    view.textColor = empty ? NSColor.secondaryLabelColor : NSColor.textColor;
    view.autoresizingMask = NSViewWidthSizable;
    view.verticallyResizable = YES;
    view.textContainer.widthTracksTextView = YES;
    scroll.documentView = view;
    [self.contentView addSubview:scroll];
}
- (NSString *)code {
    return _payload[@"qr_payloads"][_codes.indexOfSelectedItem];
}
- (NSURL *)webURL {
    NSURL *url = [NSURL URLWithString:self.code encodingInvalidCharacters:NO];
    NSString *scheme = url.scheme.lowercaseString;
    return url.host.length && ([scheme isEqual:@"http"] || [scheme isEqual:@"https"]) ? url : nil;
}
- (void)changeCode:(id)sender {
    (void)sender;
    _openButton.enabled = self.webURL != nil;
}
- (void)openCode:(id)sender {
    (void)sender;
    NSURL *url = self.webURL;
    if (url)
        [NSWorkspace.sharedWorkspace openURL:url];
}
- (void)flashButton:(NSButton *)sender {
    NSImage *orig = sender.image;
    NSColor *origTint = sender.contentTintColor;
    sender.image = SNSymbol(@"checkmark", 13, NSFontWeightSemibold);
    sender.contentTintColor = NSColor.controlAccentColor;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 900 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
      sender.image = orig;
      sender.contentTintColor = origTint;
    });
}
- (void)copyValue:(NSButton *)sender {
    NSString *s =
        sender.tag == 1 ? self.code : SNValue(_payload[sender.tag == 2 ? @"ocr_text" : @"translated_text"]);
    if (!s.length)
        return;
    NSPasteboard *p = NSPasteboard.generalPasteboard;
    [p clearContents];
    [p setString:s forType:NSPasteboardTypeString];
    [self flashButton:sender];
}
- (void)translate:(NSButton *)sender {
    sender.enabled = NO;
    SNEmit(_ctx, @{@"kind" : _retry ? @"retry" : @"translate"});
}
- (void)dismiss:(id)sender {
    (void)sender;
    SNEmit(_ctx, @{@"kind" : @"close"});
    SNCloseInspector(_ctx);
}
- (void)cancelOperation:(id)sender {
    [self dismiss:sender];
}
- (void)populate {
    NSDictionary *p = _payload;
    BOOL en = [p[@"language"] hasPrefix:@"en"];
    NSArray *codes = p[@"qr_payloads"];
    CGFloat w = NSWidth(self.contentView.bounds);
    CGFloat top = NSHeight(self.contentView.bounds);

    NSTextField *title = [NSTextField labelWithString:en ? @"OCR & Translate" : @"识字与翻译"];
    title.frame = NSMakeRect(14, top - 27, 220, 18);
    title.font = [NSFont systemFontOfSize:12.5 weight:NSFontWeightSemibold];
    title.textColor = NSColor.labelColor;
    [self.contentView addSubview:title];
    [self iconButton:@"xmark"
             tooltip:en ? @"Close" : @"关闭"
               frame:NSMakeRect(w - 34, top - 31, 26, 24)
              action:@selector(dismiss:)];

    CGFloat y = top - 46;
    if (codes.count) {
        y -= 26;
        _codes = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(12, y, w - 84, 24) pullsDown:NO];
        _codes.controlSize = NSControlSizeSmall;
        [_codes addItemsWithTitles:codes];
        _codes.target = self;
        _codes.action = @selector(changeCode:);
        [self.contentView addSubview:_codes];
        NSButton *qrCopy = [self iconButton:@"doc.on.doc"
                                    tooltip:en ? @"Copy QR" : @"复制二维码"
                                      frame:NSMakeRect(w - 66, y, 26, 24)
                                     action:@selector(copyValue:)];
        qrCopy.tag = 1;
        _openButton = [self iconButton:@"arrow.up.right"
                               tooltip:en ? @"Open link" : @"打开链接"
                                 frame:NSMakeRect(w - 38, y, 26, 24)
                                action:@selector(openCode:)];
        [self changeCode:nil];
        y -= 10;
    }

    NSString *ocr = SNValue(p[@"ocr_text"]), *translated = SNValue(p[@"translated_text"]),
             *error = SNValue(p[@"translate_error"]);
    BOOL loadingOcr = [p[@"loading_ocr"] boolValue];
    BOOL loadingTrans = [p[@"loading_translate"] boolValue];

    // OCR header row
    y -= 22;
    NSTextField *ocrLabel = [NSTextField labelWithString:@"OCR"];
    ocrLabel.frame = NSMakeRect(14, y + 2, 160, 18);
    ocrLabel.font = [NSFont systemFontOfSize:11.5 weight:NSFontWeightMedium];
    ocrLabel.textColor = NSColor.secondaryLabelColor;
    [self.contentView addSubview:ocrLabel];
    NSButton *copyOcr = [self iconButton:@"doc.on.doc"
                                 tooltip:en ? @"Copy original" : @"复制原文"
                                   frame:NSMakeRect(w - 38, y - 1, 26, 24)
                                  action:@selector(copyValue:)];
    copyOcr.tag = 2;
    copyOcr.enabled = ocr.length > 0;

    CGFloat ocrH = codes.count ? 116 : 140;
    y -= ocrH + 4;
    [self text:loadingOcr ? @"" : ocr
        placeholder:loadingOcr ? (en ? @"Recognizing…" : @"识别中…")
                               : (en ? @"No text detected" : @"未识别到文字")
              frame:NSMakeRect(12, y, w - 24, ocrH)];

    // Translation header row
    y -= 30;
    NSString *provName = SNValue(p[@"translate_provider"]);
    NSString *transTitle = provName.length ? provName : (en ? @"Translation" : @"译文");
    NSTextField *provider = [NSTextField labelWithString:transTitle];
    provider.frame = NSMakeRect(14, y + 2, w - 110, 18);
    provider.font = [NSFont systemFontOfSize:11.5 weight:NSFontWeightMedium];
    provider.textColor = NSColor.secondaryLabelColor;
    [self.contentView addSubview:provider];

    _retry = translated.length || error.length;
    NSButton *translateBtn =
        [self iconButton:_retry ? @"arrow.triangle.2.circlepath" : @"translate"
                 tooltip:_retry ? (en ? @"Try another" : @"换一家") : (en ? @"Translate" : @"翻译")
                   frame:NSMakeRect(w - 66, y - 1, 26, 24)
                  action:@selector(translate:)];
    translateBtn.enabled = _ctx && !loadingTrans && ocr.length > 0;
    NSButton *copyTrans = [self iconButton:@"doc.on.doc"
                                   tooltip:en ? @"Copy translation" : @"复制译文"
                                     frame:NSMakeRect(w - 38, y - 1, 26, 24)
                                    action:@selector(copyValue:)];
    copyTrans.tag = 3;
    copyTrans.enabled = translated.length > 0;

    CGFloat transH = MAX(72, y - 16);
    [self text:loadingTrans ? @"" : (error ?: translated)
        placeholder:loadingTrans ? (en ? @"Translating…" : @"翻译中…")
                                 : (en ? @"Click translate" : @"点击翻译")
              frame:NSMakeRect(12, 12, w - 24, transH)];
}
@end

void SNCloseInspector(uint64_t ctx) {
    if (ctx && ctx != inspector.ctx)
        return;
    if (inspector)
        SNEmit(inspector.ctx, @{@"kind" : @"closed"});
    [inspector orderOut:nil];
    inspector = nil;
}
id SNInspector(NSDictionary *payload, uint64_t ctx) {
    CGRect anchor = SNFlip(SNBounds(payload[@"anchor"]));
    NSScreen *screen = NSScreen.mainScreen;
    CGFloat best = 0;
    for (NSScreen *candidate in NSScreen.screens) {
        CGRect area = NSIntersectionRect(anchor, candidate.frame);
        if (area.size.width * area.size.height > best) {
            screen = candidate;
            best = area.size.width * area.size.height;
        }
    }
    CGRect work = screen.visibleFrame;
    CGFloat x = NSMaxX(anchor) + 10;
    if (x + 376 > NSMaxX(work))
        x = NSMinX(anchor) - 386;
    CGRect frame = NSMakeRect(MAX(NSMinX(work), MIN(x, NSMaxX(work) - 376)),
                              MAX(NSMinY(work), MIN(NSMaxY(anchor) - 382, NSMaxY(work) - 382)), 376, 382);
    SNCloseInspector(0);
    inspector = [[SNInspectorPanel alloc]
        initWithContentRect:frame
                  styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                    backing:NSBackingStoreBuffered
                      defer:NO];
    inspector.opaque = NO;
    inspector.backgroundColor = NSColor.clearColor;
    inspector.hidesOnDeactivate = NO;
    inspector.floatingPanel = YES;
    inspector.level = NSFloatingWindowLevel + 1;
    inspector.hasShadow = NO;
    inspector.animationBehavior = NSWindowAnimationBehaviorNone;
    inspector.collectionBehavior =
        NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    inspector.contentView = [[SNInspectorRoot alloc] initWithFrame:NSMakeRect(0, 0, 376, 382)];
    inspector.ctx = ctx;
    inspector.payload = payload;
    [inspector populate];
    [inspector makeKeyAndOrderFront:nil];
    return @YES;
}
