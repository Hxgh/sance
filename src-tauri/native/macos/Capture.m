#import "SanceNative.h"
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <stdatomic.h>
#import <unistd.h>

static SNCaptureSession *current; // main queue only
// Only bridge a stale negative preflight after an actual grant. Once preflight
// catches up, a later revocation must not be hidden by an old successful capture.
static atomic_bool verifiedWhilePreflightPending = false;

bool sn_screen_capture_access(void) {
    if (!CGPreflightScreenCaptureAccess())
        return atomic_load(&verifiedWhilePreflightPending);
    atomic_store(&verifiedWhilePreflightPending, false);
    return true;
}

static void captureGranted(void) {
    atomic_store(&verifiedWhilePreflightPending, !CGPreflightScreenCaptureAccess());
}

static BOOL captureDenied(NSError *error) {
    if (![error.domain isEqualToString:SCStreamErrorDomain] || error.code != SCStreamErrorUserDeclined)
        return NO;
    atomic_store(&verifiedWhilePreflightPending, false);
    return YES;
}

id SNRequestScreenCapture(void) {
    if (sn_screen_capture_access())
        return @YES;
    if (CGRequestScreenCaptureAccess()) {
        captureGranted();
        return @YES;
    }
    // Only an explicit user request may prompt. The settings panel rechecks
    // asynchronously; a slow reply is not a denial.
    [SCShareableContent
        getShareableContentExcludingDesktopWindows:NO
                               onScreenWindowsOnly:YES
                                 completionHandler:^(SCShareableContent *content, NSError *error) {
                                   if (!error && content.displays.count) {
                                       captureGranted();
                                   } else if (captureDenied(error)) {
                                       dispatch_async(dispatch_get_main_queue(), ^{
                                         if (!sn_screen_capture_access())
                                             SNOpenPrivacyPane(@"ScreenCapture");
                                       });
                                   }
                                 }];
    return @YES;
}

static NSArray *windows(void) {
    NSArray *list = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    NSMutableArray *result = [NSMutableArray array];
    for (NSDictionary *w in list) {
        NSNumber *pid = w[(__bridge id)kCGWindowOwnerPID];
        CGRect r;
        if (pid.intValue == getpid() || [w[(__bridge id)kCGWindowAlpha] doubleValue] <= 0.01 ||
            !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)w[(__bridge id)kCGWindowBounds],
                                                    &r) ||
            r.size.width < 4 || r.size.height < 4)
            continue;
        [result addObject:@{
            @"pid" : pid,
            @"window_id" : w[(__bridge id)kCGWindowNumber],
            @"rect" : SNRect(r),
            @"source_app" : w[(__bridge id)kCGWindowOwnerName] ?: NSNull.null,
            @"level" : @"window"
        }];
    }
    return result;
}

static NSData *pixels(CGImageRef image) {
    size_t w = CGImageGetWidth(image), h = CGImageGetHeight(image);
    if (!w || !h || w > 134217728 / h)
        return nil;
    NSMutableData *data = [NSMutableData dataWithLength:w * h * 4];
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef c = CGBitmapContextCreate(data.mutableBytes, w, h, 8, w * 4, space,
                                           kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
    CGColorSpaceRelease(space);
    if (!c)
        return nil;
    CGContextDrawImage(c, CGRectMake(0, 0, w, h), image);
    CGContextRelease(c);
    uint8_t *p = data.mutableBytes;
    for (size_t i = 3; i < data.length; i += 4)
        p[i] = 255;
    return data;
}

@implementation SNCaptureSession
- (BOOL)active {
    return current == self;
}
- (void)finish:(NSDictionary *)event {
    if (!self.active)
        return;
    uint64_t ctx = self.ctx;
    // Detach before ordering out: AppKit may synchronously re-enter a shortcut handler.
    NSArray *closing = self.panels.copy;
    [self.panels removeAllObjects];
    current = nil;
    for (NSPanel *p in closing)
        [p orderOut:nil];
    [NSCursor.arrowCursor set];
    SNEmit(ctx, event);
}
- (BOOL)commit:(NSString *)action {
    if (!self.active || CGRectIsEmpty(self.selection))
        return NO;
    SNPrepareCommit(self);
    [self
        finish:@{@"kind" : action, @"rect" : SNRect(self.selection), @"source" : self.source ?: NSNull.null}];
    return YES;
}
- (void)start {
    self.windows = windows();
    self.panels = [NSMutableArray array];
    self.annotations = [NSMutableArray array];
    self.activeTool = 0;
    self.activeSize = 1;
    self.activeColor = 0;
    self.mosaicStyle = 0;
    self.mosaicBrush = NO;
    uint64_t ctx = self.ctx;
    [SCShareableContent
        getShareableContentExcludingDesktopWindows:NO
                               onScreenWindowsOnly:YES
                                 completionHandler:^(SCShareableContent *content, NSError *error) {
                                   if (error || !content.displays.count) {
                                       BOOL denied = captureDenied(error);
                                       NSString *reason =
                                           denied ? @"permission_denied:screen_capture"
                                                  : (error.localizedDescription ?: @"no_displays");
                                       dispatch_async(dispatch_get_main_queue(), ^{
                                         [self finish:SNError(reason)];
                                       });
                                       return;
                                   }
                                   NSMutableArray *excluded = [NSMutableArray array];
                                   for (SCWindow *w in content.windows)
                                       if (w.owningApplication.processID == getpid())
                                           [excluded addObject:w];
                                   NSMutableDictionary *frames = [NSMutableDictionary dictionary],
                                                       *sizes = [NSMutableDictionary dictionary];
                                   for (SCDisplay *display in content.displays) {
                                       SCContentFilter *filter =
                                           [[SCContentFilter alloc] initWithDisplay:display
                                                                   excludingWindows:excluded];
                                       SCStreamConfiguration *config = [SCStreamConfiguration new];
                                       CGRect bounds = display.frame;
                                       config.width = lround(bounds.size.width * filter.pointPixelScale);
                                       config.height = lround(bounds.size.height * filter.pointPixelScale);
                                       config.pixelFormat = kCVPixelFormatType_32BGRA;
                                       config.colorSpaceName = kCGColorSpaceSRGB;
                                       config.showsCursor = NO;
                                       NSNumber *key = @(display.displayID);
                                       [SCScreenshotManager
                                           captureImageWithFilter:filter
                                                    configuration:config
                                                completionHandler:^(CGImageRef image, NSError *failure) {
                                                  NSData *data = image ? pixels(image) : nil;
                                                  uint32_t w = image ? (uint32_t)CGImageGetWidth(image) : 0,
                                                           h = image ? (uint32_t)CGImageGetHeight(image) : 0;
                                                  BOOL ok = data && sn_frame(ctx, key.unsignedIntValue,
                                                                             bounds, data.bytes, w, h);
                                                  dispatch_async(dispatch_get_main_queue(), ^{
                                                    if (!self.active)
                                                        return;
                                                    if (!ok) {
                                                        NSString *reason = captureDenied(failure)
                                                            ? @"permission_denied:screen_capture"
                                                            : (failure.localizedDescription ?: @"display_capture_failed");
                                                        [self finish:SNError(reason)];
                                                        return;
                                                    }
                                                    frames[key] = data;
                                                    sizes[key] = [NSValue valueWithSize:NSMakeSize(w, h)];
                                                    if (frames.count == content.displays.count) {
                                                        captureGranted();
                                                        SNEmit(ctx, @{
                                                            @"kind" : @"frozen",
                                                            @"candidates" : self.windows
                                                        });
                                                        if (self.active)
                                                            SNPresent(self, frames, sizes);
                                                    }
                                                  });
                                                }];
                                   }
                                 }];
}
@end

id SNCapture(NSDictionary *a) {
    uint64_t session = [a[@"session"] unsignedLongLongValue];
    if ([a[@"op"] isEqual:@"capture"]) {
        if (current)
            return SNError(@"capture_busy");
        current = [SNCaptureSession new];
        current.session = session;
        current.ctx = [a[@"ctx"] unsignedLongLongValue];
        current.ax = [a[@"ax"] boolValue] && sn_accessibility_access();
        current.english = [SNValue(a[@"language"]) hasPrefix:@"en"];
        NSString *pinShortcut = SNValue(a[@"pin_shortcut"]);
        current.pinShortcut = pinShortcut.length ? pinShortcut : @"F3";
        [current start];
        return @YES;
    }
    if (!current || current.session != session)
        return @NO;
    if ([a[@"op"] isEqual:@"capturePin"])
        return @([current commit:@"pin"]);
    [current finish:@{@"kind" : @"cancel"}];
    return @YES;
}
