#import "SanceNative.h"
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <stdatomic.h>
#import <unistd.h>

static SNCaptureSession *current; // main queue only
static _Atomic BOOL gScreenCaptureVerified = NO;

BOOL SNIsScreenCaptureVerified(void) { return atomic_load(&gScreenCaptureVerified); }
void SNMarkScreenCaptureVerified(BOOL verified) { atomic_store(&gScreenCaptureVerified, verified); }

static NSArray *onScreenWindows(void) {
    return CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
}

BOOL SNHasScreenCapturePermission(void) {
    if (CGPreflightScreenCaptureAccess() || SNIsScreenCaptureVerified())
        return YES;

    // Other apps' titles are redacted without access. Never cache this passive signal.
    NSArray *excluded = @[ @"Window Server", @"Dock", @"Control Center", @"Notification Center",
                           @"Spotlight", @"SystemUIServer", @"loginwindow" ];
    for (NSDictionary *w in onScreenWindows()) {
        NSString *owner = w[(__bridge id)kCGWindowOwnerName];
        NSString *title = w[(__bridge id)kCGWindowName];
        if ([w[(__bridge id)kCGWindowLayer] intValue] == 0 &&
            [w[(__bridge id)kCGWindowOwnerPID] intValue] != getpid() &&
            [w[(__bridge id)kCGWindowAlpha] doubleValue] > 0.01 &&
            ![excluded containsObject:owner] && title.length > 0)
            return YES;
    }
    return NO;
}

id SNRequestScreenCapture(void) {
    if (SNHasScreenCapturePermission()) {
        SNMarkScreenCaptureVerified(YES);
        return @YES;
    }
    CGRequestScreenCaptureAccess();
    // On macOS 15+, CGPreflightScreenCaptureAccess can stay cached as NO inside a running process
    // even after TCC grants ScreenCaptureKit access; probe SCShareableContent off the main thread.
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    __block BOOL granted = NO;
    [SCShareableContent
        getShareableContentExcludingDesktopWindows:NO
                               onScreenWindowsOnly:YES
                                 completionHandler:^(SCShareableContent *content, NSError *error) {
                                   if (!error && content.displays.count > 0) {
                                       granted = YES;
                                   }
                                   dispatch_semaphore_signal(sem);
                                 }];
    if (dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 2000 * NSEC_PER_MSEC)) == 0 &&
        granted) {
        SNMarkScreenCaptureVerified(YES);
        return @YES;
    }
    if (SNHasScreenCapturePermission())
        return @YES;
    dispatch_async(dispatch_get_main_queue(), ^{
      SNOpenPrivacyPane(@"ScreenCapture");
    });
    return @NO;
}

static NSArray *windows(void) {
    NSMutableArray *result = [NSMutableArray array];
    for (NSDictionary *w in onScreenWindows()) {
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
    SNEmit(ctx, event);
}
- (BOOL)commit:(NSString *)action {
    if (!self.active || CGRectIsEmpty(self.selection))
        return NO;
    [self
        finish:@{@"kind" : action, @"rect" : SNRect(self.selection), @"source" : self.source ?: NSNull.null}];
    return YES;
}
- (void)start {
    self.windows = windows();
    self.panels = [NSMutableArray array];
    uint64_t ctx = self.ctx;
    [SCShareableContent
        getShareableContentExcludingDesktopWindows:NO
                               onScreenWindowsOnly:YES
                                 completionHandler:^(SCShareableContent *content, NSError *error) {
                                   if (!content.displays.count) {
                                       BOOL denied =
                                           ([error.domain isEqualToString:SCStreamErrorDomain] &&
                                            error.code == SCStreamErrorUserDeclined) ||
                                           !CGPreflightScreenCaptureAccess();
                                       if (denied)
                                           SNMarkScreenCaptureVerified(NO);
                                       NSString *reason =
                                           denied ? @"permission_denied:screen_capture"
                                                  : (error.localizedDescription ?: @"no_displays");
                                       dispatch_async(dispatch_get_main_queue(), ^{
                                         [self finish:SNError(reason)];
                                       });
                                       return;
                                   }
                                   SNMarkScreenCaptureVerified(YES);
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
                                                        [self
                                                            finish:SNError(failure.localizedDescription
                                                                               ?: @"display_capture_failed")];
                                                        return;
                                                    }
                                                    frames[key] = data;
                                                    sizes[key] = [NSValue valueWithSize:NSMakeSize(w, h)];
                                                    if (frames.count == content.displays.count) {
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
        current.ax = [a[@"ax"] boolValue] && AXIsProcessTrusted();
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
