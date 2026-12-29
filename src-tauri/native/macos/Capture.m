#import "SanceNative.h"
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <stdatomic.h>
#import <unistd.h>

static SNCaptureSession *current; // main queue only
static BOOL recordingEnglish;
BOOL SNRecordingEnglish(void) { return recordingEnglish; }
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

// CGWindowAlpha is the window's global opacity, not the opacity of its
// contents. In particular the Dock publishes an alpha=1 display-sized surface.
static BOOL snapWindow(NSDictionary *w, CGRect r, NSMutableDictionary<NSNumber *, id> *apps) {
    pid_t pid = [w[(__bridge id)kCGWindowOwnerPID] intValue];
    NSInteger layer = [w[(__bridge id)kCGWindowLayer] integerValue];
    if (pid <= 0 || !w[(__bridge id)kCGWindowNumber] ||
        ![w[(__bridge id)kCGWindowIsOnscreen] boolValue] ||
        [w[(__bridge id)kCGWindowAlpha] doubleValue] <= 0.01 ||
        r.size.width < 4 || r.size.height < 4 || layer < NSNormalWindowLevel ||
        layer > NSFloatingWindowLevel)
        return NO;
    if (pid == getpid()) {
        NSWindow *own = [NSApp windowWithWindowNumber:[w[(__bridge id)kCGWindowNumber] integerValue]];
        return own.visible && !own.miniaturized &&
               ((own.styleMask & NSWindowStyleMaskTitled) || [own.identifier isEqual:@"SancePin"]);
    }
    if (!apps[@(pid)])
        apps[@(pid)] = [NSRunningApplication runningApplicationWithProcessIdentifier:pid] ?: NSNull.null;
    NSRunningApplication *app = SNValue(apps[@(pid)]);
    NSString *bundle = app.bundleIdentifier;
    if (app.hidden || app.terminated || [bundle isEqual:@"com.apple.dock"] ||
        [bundle isEqual:@"com.apple.WindowServer"] || [bundle isEqual:@"com.apple.controlcenter"] ||
        [bundle isEqual:@"com.apple.systemuiserver"] || [bundle hasPrefix:@"com.apple.wallpaper"])
        return NO;
    // Titles can be withheld by TCC. Keep real untitled document windows,
    // but not full-display helper surfaces owned by background agents.
    if (![w[(__bridge id)kCGWindowName] length] &&
        (layer != NSNormalWindowLevel || !app || app.activationPolicy != NSApplicationActivationPolicyRegular)) {
        for (NSScreen *screen in NSScreen.screens)
            if (CGRectContainsRect(r, SNFlip(screen.frame)))
                return NO;
    }
    return YES;
}

static NSArray *windows(void) {
    NSArray *list = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    NSMutableArray *result = [NSMutableArray array];
    NSMutableDictionary<NSNumber *, id> *apps = [NSMutableDictionary dictionary];
    NSMutableDictionary<NSNumber *, NSString *> *names = [NSMutableDictionary dictionary];
    for (NSDictionary *w in list) {
        NSNumber *pid = w[(__bridge id)kCGWindowOwnerPID];
        CGRect r;
        if (!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)w[(__bridge id)kCGWindowBounds],
                                                    &r) ||
            !snapWindow(w, r, apps))
            continue;
        if (!names[pid]) {
            NSRunningApplication *app = SNValue(apps[pid]);
            names[pid] = w[(__bridge id)kCGWindowOwnerName] ?: app.localizedName ?: @"";
        }
        [result addObject:@{
            @"pid" : pid,
            @"window_id" : w[(__bridge id)kCGWindowNumber],
            @"rect" : SNRect(r),
            @"source_app" : names[pid].length ? names[pid] : NSNull.null,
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
                                           kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst);
    CGColorSpaceRelease(space);
    if (!c)
        return nil;
    // An opaque source drawn into a real alpha channel synthesizes 0xff,
    // unlike the unspecified padding byte of a skip-first destination.
    CGContextSetBlendMode(c, kCGBlendModeCopy);
    CGContextDrawImage(c, CGRectMake(0, 0, w, h), image);
    CGContextRelease(c);
    CGImageAlphaInfo alpha = CGImageGetAlphaInfo(image);
    if (alpha != kCGImageAlphaNone && alpha != kCGImageAlphaNoneSkipFirst &&
        alpha != kCGImageAlphaNoneSkipLast) {
        uint32_t *p = data.mutableBytes;
        size_t count = w * h;
        // Check one cache line at a time; opaque desktop frames need no writes.
        for (size_t i = 0; i < count; i += 32) {
            size_t end = MIN(i + 32, count);
            uint32_t mask = UINT32_MAX;
            for (size_t j = i; j < end; j++)
                mask &= p[j];
            if (mask < 0xff000000u)
                for (size_t j = i; j < end; j++)
                    p[j] |= 0xff000000u;
        }
    }
    return data;
}

@implementation SNCaptureSession
- (void)setSelection:(CGRect)selection {
    if (!CGRectEqualToRect(_selection, selection)) {
        _previewToken++;
        _translations = nil;
        _reader = nil;
        _notice = nil;
        _translated = _translating = NO;
    }
    _selection = selection;
}
- (BOOL)active {
    return current == self;
}
- (void)finish:(NSDictionary *)event {
    if (!self.active)
        return;
    uint64_t ctx = self.ctx;
    if ([event[@"kind"] isEqual:@"record"])
        recordingEnglish = self.english;
    NSMutableDictionary *result = event.mutableCopy;
    NSString *kind = event[@"kind"];
    BOOL committed = [kind isEqual:@"copy"] || [kind isEqual:@"pin"] || [kind isEqual:@"save"] ||
                     [kind isEqual:@"record"];
    if (self.rememberTools && committed)
        result[@"tools"] = @{@"remember_capture_tools":@YES, @"default_redact_style":@(_mosaicStyle),
            @"default_redact_brush":@(_mosaicBrush), @"default_redact_strength":@(_redactStrength),
            @"default_annotation_size":@(_activeSize), @"default_annotation_color":@(_activeColor)};
    // Detach before ordering out: AppKit may synchronously re-enter a shortcut handler.
    NSArray *closing = self.panels.copy;
    [self.panels removeAllObjects];
    [self.annotations removeAllObjects];
    [self.redoStack removeAllObjects];
    ++self.revision;
    current = nil;
    for (NSPanel *p in closing) {
        [p orderOut:nil];
        SNReleaseOverlay(p);
    }
    [NSCursor.arrowCursor set];
    SNEmit(ctx, result);
}
- (BOOL)commit:(NSString *)action {
    if (!self.active || CGRectIsEmpty(self.selection))
        return NO;
    if (!SNPrepareCommit(self)) {
        [self finish:SNError(@"annotation_render_failed")];
        return YES; // Consumed: do not fall through to pinning the clipboard.
    }
    [self
        finish:@{@"kind" : action, @"rect" : SNRect(self.selection), @"source" : self.source ?: NSNull.null}];
    return YES;
}
- (void)start {
    self.panels = [NSMutableArray array];
    self.annotations = [NSMutableArray array];
    self.activeTool = 0;
    self.redoStack = [NSMutableArray array];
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
                                   // Take z-order alongside the frame requests, not before shareable
                                   // content discovery. A just-ordered pin may not yet be registered
                                   // with WindowServer at shortcut time. This main-queue block precedes
                                   // all frame completion blocks and creation of the overlay panels.
                                   dispatch_async(dispatch_get_main_queue(), ^{
                                     if (self.active)
                                         self.windows = windows();
                                   });
                                   // Capture happens before overlay panels exist, so include Sance's own windows.
                                   NSMutableDictionary *frames = [NSMutableDictionary dictionary],
                                                       *images = [NSMutableDictionary dictionary];
                                   for (SCDisplay *display in content.displays) {
                                       SCContentFilter *filter =
                                           [[SCContentFilter alloc] initWithDisplay:display
                                                                   excludingWindows:@[]];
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
                                                  id frozen = ok ? (__bridge id)image : nil;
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
                                                    images[key] = frozen;
                                                    if (frames.count == content.displays.count) {
                                                        captureGranted();
                                                        SNEmit(ctx, @{
                                                            @"kind" : @"frozen",
                                                            @"candidates" : self.windows
                                                        });
                                                        if (self.active)
                                                            SNPresent(self, frames, images);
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
        current.frameColor = SNColorFromHex(SNValue(a[@"frame_color"]) ?: @"#C7A96B");
        NSDictionary *tools = a[@"tools"];
        current.rememberTools = [tools[@"remember_capture_tools"] boolValue];
        current.activeSize = [tools[@"default_annotation_size"] ?: @1 integerValue];
        current.activeColor = [tools[@"default_annotation_color"] integerValue];
        current.mosaicStyle = [tools[@"default_redact_style"] ?: @1 integerValue];
        current.mosaicBrush = [tools[@"default_redact_brush"] boolValue];
        current.redactStrength = [tools[@"default_redact_strength"] ?: @0.32 doubleValue];
        [current start];
        return @YES;
    }
    if (!current || current.session != session)
        return @NO;
    if ([a[@"op"] isEqual:@"captureOverlay"]) {
        if (current.previewToken != [a[@"token"] unsignedIntegerValue])
            return @NO;
        NSDictionary *result = a[@"result"];
        current.notice = nil;
        if (current.translating) {
            current.translating = NO;
            current.translations = result[@"translations"];
            current.translated = current.translations.count > 0;
            if (!current.translated)
                current.notice = current.english ? @"Translation unavailable" : @"暂无译文";
        } else if (current.reader) {
            current.reader.lines = result[@"blocks"];
            current.reader.codes = result[@"codes"];
            if (!current.reader.lines.count && !current.reader.codes.count)
                current.notice = current.english ? @"No text found" : @"未识别到文字";
        }
        SNRefreshOverlays(current);
        return @YES;
    }
    if ([a[@"op"] isEqual:@"capturePin"])
        return @([current commit:@"pin"]);
    [current finish:@{@"kind" : @"cancel"}];
    return @YES;
}
