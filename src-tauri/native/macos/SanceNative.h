#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>

// Buffers are borrowed for the duration of a synchronous call only.
char *sn_call(const char *json, const uint8_t *bytes, size_t count);
void sn_free(char *response);
void sn_event(uint64_t ctx, const char *json);
bool sn_frame(uint64_t ctx, uint32_t display, CGRect bounds, const uint8_t *bytes, uint32_t width,
              uint32_t height);
bool sn_annotated(uint64_t ctx, const uint8_t *bytes, uint32_t width, uint32_t height);
CGRect sn_edge(uint64_t ctx, CGPoint cursor, CGRect bounds);
CGPoint sn_snap(uint64_t ctx, CGRect moving, CGPoint *latch);
double sn_flip(double height, double y, double h);
char *sn_drag_path(const uint8_t *png, size_t length);
void sn_drop_path(char *path);

static inline CGRect SNFlip(CGRect r) {
    r.origin.y = sn_flip(NSMaxY(NSScreen.screens.firstObject.frame), r.origin.y, r.size.height);
    return r;
}
static inline NSDictionary *SNRect(CGRect r) {
    return @{
        @"x" : @(r.origin.x),
        @"y" : @(r.origin.y),
        @"width" : @(r.size.width),
        @"height" : @(r.size.height)
    };
}
static inline CGRect SNBounds(NSDictionary *r) {
    return CGRectMake([r[@"x"] doubleValue], [r[@"y"] doubleValue], [r[@"width"] doubleValue],
                      [r[@"height"] doubleValue]);
}
static inline NSDictionary *SNError(NSString *reason) { return @{@"error" : reason ?: @"native_error"}; }
static inline id SNValue(id obj) { return obj == NSNull.null ? nil : obj; }
static inline BOOL SNReduceMotion(void) {
    return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
}
static inline NSColor *SNColorFromHex(NSString *hex) {
    NSString *s = [hex stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if ([s hasPrefix:@"#"])
        s = [s substringFromIndex:1];
    unsigned int val = 0;
    if (s.length == 6 && [[NSScanner scannerWithString:s] scanHexInt:&val]) {
        return [NSColor colorWithSRGBRed:((val >> 16) & 0xFF) / 255.0
                                   green:((val >> 8) & 0xFF) / 255.0
                                    blue:(val & 0xFF) / 255.0
                                   alpha:1.0];
    }
    return [NSColor colorWithSRGBRed:199.0 / 255.0 green:169.0 / 255.0 blue:107.0 / 255.0 alpha:1.0];
}
static inline CGFloat SNSafeFontSize(CGFloat size) {
    if (!isfinite(size) || size <= 0.0)
        return 12.0;
    return MIN(MAX(size, 6.0), 128.0);
}
static inline NSFont *SNSystemFont(CGFloat size, NSFontWeight weight) {
    CGFloat pt = SNSafeFontSize(size);
    NSFont *f = [NSFont systemFontOfSize:pt weight:weight];
    if (!f)
        f = [NSFont systemFontOfSize:pt];
    if (!f)
        f = [NSFont labelFontOfSize:pt];
    if (!f)
        f = [NSFont userFontOfSize:pt];
    return f;
}
static inline NSFont *SNMonoDigitFont(CGFloat size, NSFontWeight weight) {
    CGFloat pt = SNSafeFontSize(size);
    // Resident .SFNS tabular digits avoid intermittent nil returns from SFMono fontd lookup
    // inside NSViewBackingLayer display transactions on newer macOS releases.
    NSFont *f = [NSFont monospacedDigitSystemFontOfSize:pt weight:weight];
    if (!f)
        f = [NSFont userFixedPitchFontOfSize:pt];
    if (!f)
        f = SNSystemFont(pt, weight);
    return f;
}
static inline NSFont *SNMonoFont(CGFloat size, NSFontWeight weight) {
    CGFloat pt = SNSafeFontSize(size);
    NSFont *f = [NSFont monospacedSystemFontOfSize:pt weight:weight];
    if (!f)
        f = [NSFont userFixedPitchFontOfSize:pt];
    if (!f)
        f = SNMonoDigitFont(pt, weight);
    return f;
}
static inline NSDictionary<NSAttributedStringKey, id> *SNTextAttrs(NSFont *font, NSColor *color,
                                                                    NSParagraphStyle *style) {
    NSMutableDictionary<NSAttributedStringKey, id> *attrs = [NSMutableDictionary dictionaryWithCapacity:3];
    if (font)
        attrs[NSFontAttributeName] = font;
    if (color)
        attrs[NSForegroundColorAttributeName] = color;
    if (style)
        attrs[NSParagraphStyleAttributeName] = style;
    return attrs;
}
static inline NSImage *SNSymbol(NSString *name, CGFloat pt, NSFontWeight weight) {
    NSImage *img = [NSImage imageWithSystemSymbolName:name accessibilityDescription:nil];
    if (!img)
        return nil;
    NSImageSymbolConfiguration *cfg =
        [NSImageSymbolConfiguration configurationWithPointSize:pt weight:weight scale:NSImageSymbolScaleMedium];
    NSImage *styled = [img imageWithSymbolConfiguration:cfg];
    return styled ?: img;
}
void SNEmit(uint64_t ctx, NSDictionary *event);
CGImageRef SNImage(NSDictionary *args, NSData *bytes) CF_RETURNS_RETAINED;
id SNRecognize(NSDictionary *args, NSData *bytes);
id SNCapture(NSDictionary *args);
id SNRecording(NSDictionary *args);
id SNConvertMp4ToGif(NSDictionary *args);
void SNShowRecordNotice(NSString *text);
BOOL SNRecordingEnglish(void);
void SNReleaseOverlay(NSPanel *panel);
bool sn_screen_capture_access(void);
bool sn_accessibility_access(void);
BOOL SNOpenPrivacyPane(NSString *pane);
id SNRequestScreenCapture(void);
id SNPin(NSDictionary *args, NSData *bytes);
@interface SNKeyPanel : NSPanel
@end

void SNDrawTranslations(NSArray *blocks, CGRect rect);
id SNRecognizeImage(CGImageRef image, NSArray *languages);
@interface SNTextSelection : NSObject
@property(copy) NSArray *lines, *codes;
@property NSInteger anchor, focus, hoverLine, hoverButton;
@property CGPoint start, end, pressPoint;
@property CGRect avoidRect;
@property BOOL dragged, selecting, english;
@property(strong) NSColor *accentColor;
@property(copy) NSString *copied;
@property(copy) void (^onCopied)(NSString *text);
- (void)draw:(CGRect)rect bounds:(CGRect)bounds;
- (void)draw:(CGRect)rect;
- (NSArray *)buttons:(CGRect)rect bounds:(CGRect)bounds;
- (NSArray *)buttons:(CGRect)rect;
- (BOOL)hover:(CGPoint)p inRect:(CGRect)rect bounds:(CGRect)bounds;
- (NSInteger)hitButton:(CGPoint)p inRect:(CGRect)rect bounds:(CGRect)bounds;
- (BOOL)press:(CGPoint)p inRect:(CGRect)rect bounds:(CGRect)bounds clickCount:(NSInteger)clicks view:(NSView *)view;
- (void)press:(CGPoint)p inRect:(CGRect)rect view:(NSView *)view;
- (void)drag:(CGPoint)p inRect:(CGRect)rect;
- (void)releaseDrag;
- (void)selectAll:(NSView *)view;
- (void)clearSelection:(NSView *)view;
- (BOOL)hasSelection;
- (NSString *)allText;
- (NSString *)selectedText;
- (void)copySelection:(NSView *)view;
- (void)copyAll:(NSView *)view;
@end

@interface SNCaptureSession : NSObject
@property uint64_t ctx, session;
@property BOOL ax, english;
@property(copy) NSString *pinShortcut;
@property(strong) NSColor *frameColor;
@property(copy) NSArray<NSDictionary *> *windows;
@property(strong) NSMutableArray<NSPanel *> *panels;
@property(strong) NSMutableArray *annotations, *redoStack;
@property(strong) SNTextSelection *reader;
@property(copy) NSArray *translations;
@property BOOL translating, translated, rememberTools;
@property NSUInteger previewToken;
@property(copy) NSString *notice;
@property NSInteger activeTool, activeSize, activeColor, mosaicStyle;
@property CGFloat redactStrength;
@property BOOL mosaicBrush;
@property(nonatomic) CGRect selection;
@property(copy) NSString *source;
@property BOOL locked;
@property CGPoint cursor;
@property NSUInteger revision;
- (BOOL)active;
- (void)finish:(NSDictionary *)event;
- (BOOL)commit:(NSString *)action;
@end
BOOL SNPrepareCommit(SNCaptureSession *capture);
void SNRefreshOverlays(SNCaptureSession *capture);
void SNPresent(SNCaptureSession *capture, NSDictionary<NSNumber *, NSData *> *frames,
               NSDictionary<NSNumber *, id> *images);
