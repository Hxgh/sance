#import "SanceNative.h"

@interface SNInspectorPanel : SNKeyPanel
@property uint64_t ctx;
@property(copy) NSDictionary *payload;
@property(strong) NSPopUpButton *codes;
@property(strong) NSButton *openButton;
@property BOOL retry;
@end
static SNInspectorPanel *inspector;

@implementation SNInspectorPanel
- (NSButton *)button:(NSString *)title frame:(CGRect)frame action:(SEL)selector {
    NSButton *b = [NSButton buttonWithTitle:title target:self action:selector];
    b.frame = frame;
    b.bordered = NO;
    b.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    b.contentTintColor = NSColor.controlAccentColor;
    [self.contentView addSubview:b];
    return b;
}
- (void)text:(NSString *)value frame:(CGRect)frame {
    NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:frame];
    scroll.hasVerticalScroller = YES;
    scroll.autohidesScrollers = YES;
    NSTextView *view =
        [[NSTextView alloc] initWithFrame:NSMakeRect(0, 0, frame.size.width, frame.size.height)];
    view.editable = NO;
    view.selectable = YES;
    view.textContainerInset = NSMakeSize(5, 7);
    view.font = [NSFont systemFontOfSize:14];
    view.string = value ?: @"";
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
    _openButton.enabled = self.webURL != nil;
}
- (void)openCode:(id)sender {
    NSURL *url = self.webURL;
    if (url)
        [NSWorkspace.sharedWorkspace openURL:url];
}
- (void)copyValue:(NSButton *)sender {
    NSString *s =
        sender.tag == 1 ? self.code : SNValue(_payload[sender.tag == 2 ? @"ocr_text" : @"translated_text"]);
    if (!s.length)
        return;
    NSPasteboard *p = NSPasteboard.generalPasteboard;
    [p clearContents];
    [p setString:s forType:NSPasteboardTypeString];
}
- (void)translate:(NSButton *)sender {
    sender.enabled = NO;
    SNEmit(_ctx, @{@"kind" : _retry ? @"retry" : @"translate"});
}
- (void)dismiss:(id)sender {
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
    CGFloat top = NSHeight(self.contentView.bounds);
    [self button:@"×" frame:NSMakeRect(340, top - 31, 30, 26) action:@selector(dismiss:)];
    if (codes.count) {
        _codes = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(10, top - 32, 215, 26) pullsDown:NO];
        [_codes addItemsWithTitles:codes];
        _codes.target = self;
        _codes.action = @selector(changeCode:);
        [self.contentView addSubview:_codes];
        [self button:en ? @"Copy" : @"复制"
               frame:NSMakeRect(225, top - 31, 55, 26)
              action:@selector(copyValue:)]
            .tag = 1;
        _openButton = [self button:en ? @"Open" : @"打开"
                             frame:NSMakeRect(280, top - 31, 55, 26)
                            action:@selector(openCode:)];
        [self changeCode:nil];
    }
    NSString *ocr = SNValue(p[@"ocr_text"]), *translated = SNValue(p[@"translated_text"]),
             *error = SNValue(p[@"translate_error"]);
    BOOL loading = [p[@"loading_translate"] boolValue];
    [self text:[p[@"loading_ocr"] boolValue] ? (en ? @"Recognizing…" : @"识别中…") : ocr
         frame:NSMakeRect(12, 207, 352, 135)];
    NSButton *copy = [self button:en ? @"Copy original" : @"复制原文"
                            frame:NSMakeRect(253, 177, 110, 26)
                           action:@selector(copyValue:)];
    copy.tag = 2;
    copy.enabled = ocr.length > 0;
    NSTextField *provider =
        [NSTextField labelWithString:SNValue(p[@"translate_provider"]) ?: (en ? @"Translation" : @"翻译")];
    provider.frame = NSMakeRect(14, 151, 340, 20);
    provider.textColor = NSColor.secondaryLabelColor;
    [self.contentView addSubview:provider];
    [self text:loading ? (en ? @"Translating…" : @"翻译中…") : (error ?: translated)
         frame:NSMakeRect(12, 43, 352, 106)];
    _retry = translated.length || error.length;
    NSButton *translate =
        [self button:_retry ? (en ? @"Try another" : @"换一家") : (en ? @"Translate" : @"翻译")
               frame:NSMakeRect(10, 9, 105, 26)
              action:@selector(translate:)];
    translate.enabled = _ctx && !loading && ocr.length;
    copy = [self button:en ? @"Copy translation" : @"复制译文"
                  frame:NSMakeRect(230, 9, 134, 26)
                 action:@selector(copyValue:)];
    copy.tag = 3;
    copy.enabled = translated.length > 0;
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
    inspector.hidesOnDeactivate = NO;
    inspector.floatingPanel = YES;
    inspector.level = NSFloatingWindowLevel + 1;
    inspector.hasShadow = NO;
    inspector.collectionBehavior =
        NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    inspector.ctx = ctx;
    inspector.payload = payload;
    [inspector populate];
    [inspector makeKeyAndOrderFront:nil];
    return @YES;
}
