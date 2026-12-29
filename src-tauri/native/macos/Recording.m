#import "SanceNative.h"
#import <AVFoundation/AVFoundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <VideoToolbox/VideoToolbox.h>
#import <ImageIO/ImageIO.h>

static CGImageRef scaleCGImage(CGImageRef src, CGFloat maxSide, CGContextRef *scratch) {
    if (!src)
        return NULL;
    CGFloat w = CGImageGetWidth(src), h = CGImageGetHeight(src);
    if (maxSide <= 0 || MAX(w, h) <= maxSide) {
        CGImageRetain(src);
        return src;
    }
    CGFloat s = maxSide / MAX(w, h);
    size_t nw = MAX(2, (size_t)(2 * llround(w * s / 2.0)));
    size_t nh = MAX(2, (size_t)(2 * llround(h * s / 2.0)));
    CGContextRef ctx = *scratch;
    if (!ctx || CGBitmapContextGetWidth(ctx) != nw || CGBitmapContextGetHeight(ctx) != nh) {
        if (ctx) CGContextRelease(ctx);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        *scratch = ctx = CGBitmapContextCreate(NULL, nw, nh, 8, 0, space, (CGBitmapInfo)kCGImageAlphaNoneSkipLast);
        CGColorSpaceRelease(space);
        if (!ctx)
            return CGImageRetain(src);
        CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
    }
    CGContextDrawImage(ctx, CGRectMake(0, 0, nw, nh), src);
    return CGBitmapContextCreateImage(ctx);
}

static NSData *thumbnailFromImage(CGImageRef frame) {
    if (!frame)
        return nil;
    CGContextRef scratch = NULL;
    CGImageRef small = scaleCGImage(frame, 320, &scratch);
    if (scratch) CGContextRelease(scratch);
    if (!small)
        return nil;
    NSMutableData *data = [NSMutableData data];
    CGImageDestinationRef dest = CGImageDestinationCreateWithData(
        (__bridge CFMutableDataRef)data, (__bridge CFStringRef)UTTypePNG.identifier, 1, NULL);
    if (dest)
        CGImageDestinationAddImage(dest, small, NULL);
    BOOL ok = dest && CGImageDestinationFinalize(dest);
    if (dest) CFRelease(dest);
    CGImageRelease(small);
    return ok ? data : nil;
}

static NSData *thumbnail(CVPixelBufferRef buffer) {
    CGImageRef frame = NULL;
    if (VTCreateCGImageFromCVPixelBuffer(buffer, NULL, &frame) != noErr)
        return nil;
    NSData *data = thumbnailFromImage(frame);
    CGImageRelease(frame);
    return data;
}

static uint64_t fileBytes(NSURL *url) {
    return [NSFileManager.defaultManager attributesOfItemAtPath:url.path error:nil].fileSize;
}

// ScreenCaptureKit omits unchanged frames. Sample the decoded timeline at
// fixed intervals, holding only the current image and one look-ahead sample.
static BOOL writeGIF(AVAsset *asset, AVAssetTrack *track, NSURL *url, int count, int fps,
                     CGFloat maxSide, CGSize *outSize, NSData * __strong *outThumb) {
    AVAssetReader *reader = [[AVAssetReader alloc] initWithAsset:asset error:nil];
    if (!reader)
        return NO;
    AVAssetReaderTrackOutput *output = [AVAssetReaderTrackOutput assetReaderTrackOutputWithTrack:track
        outputSettings:@{(id)kCVPixelBufferPixelFormatTypeKey:@(kCVPixelFormatType_32BGRA)}];
    output.alwaysCopiesSampleData = NO;
    if (![reader canAddOutput:output])
        return NO;
    [reader addOutput:output];
    if (![reader startReading])
        return NO;
    CGImageDestinationRef dest = CGImageDestinationCreateWithURL(
        (__bridge CFURLRef)url, (__bridge CFStringRef)UTTypeGIF.identifier, count, NULL);
    if (!dest)
        return NO;
    NSDictionary *loop = @{(id)kCGImagePropertyGIFDictionary:@{(id)kCGImagePropertyGIFLoopCount:@0}};
    NSDictionary *delay = @{(id)kCGImagePropertyGIFDictionary:@{(id)kCGImagePropertyGIFDelayTime:@(1.0 / fps)}};
    CGImageDestinationSetProperties(dest, (__bridge CFDictionaryRef)loop);
    CMSampleBufferRef next = [output copyNextSampleBuffer];
    CGImageRef image = NULL;
    CGContextRef scratch = NULL;
    NSData *firstThumb = nil;
    BOOL ok = YES;
    for (int i = 0; i < count && ok; i++) {
        @autoreleasepool {
            CMTime target = CMTimeMake(i, fps);
            CMSampleBufferRef selected = NULL;
            while (next && ((!image && !selected) ||
                            CMTimeCompare(CMSampleBufferGetPresentationTimeStamp(next), target) <= 0)) {
                if (selected) CFRelease(selected);
                selected = next;
                next = [output copyNextSampleBuffer];
            }
            if (selected) {
                CGImageRelease(image);
                image = NULL;
                CGImageRef raw = NULL;
                OSStatus status = VTCreateCGImageFromCVPixelBuffer(
                    CMSampleBufferGetImageBuffer(selected), NULL, &raw);
                CFRelease(selected);
                if (status == noErr && raw)
                    image = scaleCGImage(raw, maxSide, &scratch);
                CGImageRelease(raw);
            }
            ok = image && reader.status != AVAssetReaderStatusFailed;
            if (ok) {
                if (i == 0) {
                    if (outSize)
                        *outSize = CGSizeMake(CGImageGetWidth(image), CGImageGetHeight(image));
                    if (outThumb && !firstThumb)
                        firstThumb = thumbnailFromImage(image);
                }
                CGImageDestinationAddImage(dest, image, (__bridge CFDictionaryRef)delay);
            }
        }
    }
    if (next) CFRelease(next);
    CGImageRelease(image);
    if (scratch) CGContextRelease(scratch);
    ok = ok && CGImageDestinationFinalize(dest);
    CFRelease(dest);
    if (ok && outThumb && !*outThumb)
        *outThumb = firstThumb;
    return ok;
}

static NSPanel *recordPanel(CGRect frame) {
    NSPanel *panel = [[NSPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.hasShadow = NO;
    panel.animationBehavior = NSWindowAnimationBehaviorNone;
    panel.hidesOnDeactivate = NO;
    panel.level = NSScreenSaverWindowLevel;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                               NSWindowCollectionBehaviorFullScreenAuxiliary;
    return panel;
}

@interface SNRecordBorder : NSView
@end
@implementation SNRecordBorder
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    [NSColor.systemRedColor setStroke];
    NSBezierPath *path = [NSBezierPath bezierPathWithRect:NSInsetRect(self.bounds, 1.25, 1.25)];
    path.lineWidth = 1.5;
    [path stroke];
}
@end

// AppKit coordinates, with the origin at bottom left.
static const CGFloat kRecBarW = 178.0;
static const CGFloat kRecBarH = 34.0;
static const CGFloat kRecBarCell = 30.0;

static CGRect barFrame(CGRect area, CGRect work) {
    CGFloat w = kRecBarW, h = kRecBarH;
    CGFloat x = MAX(NSMinX(work), MIN(NSMaxX(area) - w, NSMaxX(work) - w));
    CGFloat y = MAX(NSMinY(work), MIN(NSMinY(area), NSMaxY(work) - h));
    CGRect candidates[] = {CGRectMake(x, NSMinY(area) - h - 6, w, h),
                           CGRectMake(x, NSMaxY(area) + 6, w, h),
                           CGRectMake(NSMinX(area) - w - 6, y, w, h),
                           CGRectMake(NSMaxX(area) + 6, y, w, h)};
    for (int i = 0; i < 4; i++)
        if (CGRectContainsRect(work, candidates[i]))
            return candidates[i];
    // Full-screen selections have no usable outside edge. Keep the controls
    // visible by placing them inside the work area (the bar is excluded from
    // the capture filter).
    CGFloat x0 = round(NSMidX(work) - w / 2.0);
    CGFloat y0 = round(NSMinY(work) + 12.0);
    x0 = MAX(NSMinX(work), MIN(x0, NSMaxX(work) - w));
    y0 = MAX(NSMinY(work), MIN(y0, NSMaxY(work) - h));
    return CGRectMake(x0, y0, MIN(w, NSWidth(work)), MIN(h, NSHeight(work)));
}

static void drawSymbolRec(NSString *name, CGRect box, CGFloat pt, NSColor *tint) {
    NSImage *base = SNSymbol(name, pt, NSFontWeightMedium);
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

@interface SNRecordTipView : NSView
@property(copy) NSString *text;
@end
@implementation SNRecordTipView
- (BOOL)isFlipped { return YES; }
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    if (!_text.length) return;
    CGRect r = self.bounds;
    NSBezierPath *pill = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(r, 0.5, 0.5)
                                                         xRadius:6 yRadius:6];
    [[NSColor colorWithWhite:0.09 alpha:0.95] setFill];
    [pill fill];
    [[NSColor colorWithWhite:1.0 alpha:0.16] setStroke];
    pill.lineWidth = 1;
    [pill stroke];
    NSDictionary *attrs = @{
        NSFontAttributeName : [NSFont systemFontOfSize:11.0 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName : NSColor.whiteColor
    };
    CGSize sz = [_text sizeWithAttributes:attrs];
    [_text drawAtPoint:NSMakePoint(round((NSWidth(r) - sz.width) / 2), round((NSHeight(r) - sz.height) / 2))
        withAttributes:attrs];
}
@end

@class SNRecorder;
static SNRecorder *activeRecording; // main thread only

@interface SNRecordBarView : NSView
@property(weak) SNRecorder *recorder;
@property(copy) NSString *timeText;
@property BOOL paused, confirmDiscard, english;
@property NSInteger hoveredBtn;
@property(strong) NSTrackingArea *tracking;
@end

@interface SNRecorder : NSObject <SCStreamOutput, SCStreamDelegate> {
    // AppKit state is main-thread only. All stream/writer transitions and
    // sample callbacks are serialized on _queue, including asynchronous replies.
    NSPanel *_border, *_bar, *_tipPanel;
    SNRecordBarView *_barView;
    SNRecordTipView *_tipView;
    NSTimer *_timer;
    BOOL _english;
    double _confirmUntil;
    dispatch_queue_t _queue;
    SCStream *_stream;
    AVAssetWriter *_writer;
    AVAssetWriterInput *_input;
    NSURL *_path, *_movie;
    NSData *_thumb;
    BOOL _gif, _ending, _paused;
    int _fps, _width, _height;
    uint64_t _maxBytes;
    double _deadline, _limit, _start, _pauseAt, _offset, _last;
}
@property uint64_t session;
- (id)start:(NSDictionary *)args;
- (void)command:(NSString *)op;
- (void)barButtonPressed:(NSInteger)index;
- (void)showTip:(NSString *)text forButtonRect:(CGRect)btnRect;
- (void)hideTip;
@end

@implementation SNRecordBarView
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        _hoveredBtn = -1;
        _timeText = @"00:00";
    }
    return self;
}
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)e { (void)e; return YES; }
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking) [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingMouseMoved |
                NSTrackingActiveAlways | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (CGRect)buttonRect:(NSInteger)index {
    return CGRectMake(84.0 + index * kRecBarCell, 3.0, kRecBarCell, kRecBarH - 6.0);
}
- (NSInteger)hitButton:(CGPoint)p {
    for (NSInteger i = 0; i < 3; i++)
        if (NSPointInRect(p, [self buttonRect:i]))
            return i;
    return -1;
}
- (NSString *)tipForButton:(NSInteger)i {
    if (i == 0)
        return _paused ? (_english ? @"Resume" : @"继续录制") : (_english ? @"Pause" : @"暂停录制");
    if (i == 1)
        return _english ? @"Stop & save" : @"停止并保存";
    if (_confirmDiscard)
        return _english ? @"Click again to discard" : @"再次点击放弃录制";
    return _english ? @"Discard" : @"取消录制";
}
- (void)mouseMoved:(NSEvent *)e {
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    NSInteger idx = [self hitButton:p];
    if (idx != _hoveredBtn) {
        _hoveredBtn = idx;
        self.needsDisplay = YES;
        if (idx >= 0)
            [_recorder showTip:[self tipForButton:idx] forButtonRect:[self buttonRect:idx]];
        else
            [_recorder hideTip];
    }
    if (idx >= 0) [NSCursor.pointingHandCursor set];
    else [NSCursor.arrowCursor set];
}
- (void)mouseExited:(NSEvent *)e {
    (void)e;
    _hoveredBtn = -1;
    [_recorder hideTip];
    self.needsDisplay = YES;
}
- (void)mouseDown:(NSEvent *)e {
    CGPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    NSInteger idx = [self hitButton:p];
    if (idx < 0) return;
    [_recorder barButtonPressed:idx];
    if (_hoveredBtn == idx)
        [_recorder showTip:[self tipForButton:idx] forButtonRect:[self buttonRect:idx]];
}
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    CGRect r = self.bounds;
    NSBezierPath *bg = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(r, 0.5, 0.5) xRadius:8 yRadius:8];
    [[NSColor colorWithWhite:0.09 alpha:0.95] setFill];
    [bg fill];
    [[NSColor colorWithWhite:1.0 alpha:0.16] setStroke];
    bg.lineWidth = 1.0;
    [bg stroke];

    // Status dot / pause glyph centered vertically at y = 17.
    if (_paused) {
        [[NSColor colorWithWhite:1.0 alpha:0.62] setFill];
        NSRectFill(NSMakeRect(12.0, 12.5, 2.5, 9.0));
        NSRectFill(NSMakeRect(16.5, 12.5, 2.5, 9.0));
    } else {
        [NSColor.systemRedColor setFill];
        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(12.0, 13.5, 7.0, 7.0)] fill];
    }
    NSDictionary *timeAttrs = @{
        NSFontAttributeName : [NSFont monospacedDigitSystemFontOfSize:12.0 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName : [NSColor colorWithWhite:1.0 alpha:0.94]
    };
    CGSize tsz = [_timeText sizeWithAttributes:timeAttrs];
    [_timeText drawAtPoint:NSMakePoint(25.0, round((kRecBarH - tsz.height) / 2.0)) withAttributes:timeAttrs];

    // Hairline divider between timer and controls.
    [[NSColor colorWithWhite:1.0 alpha:0.16] setFill];
    NSRectFill(NSMakeRect(79.0, 8.0, 1.0, kRecBarH - 16.0));

    NSArray<NSString *> *icons = @[
        _paused ? @"play.fill" : @"pause.fill",
        @"stop.fill",
        _confirmDiscard ? @"trash.fill" : @"xmark"
    ];
    for (NSInteger i = 0; i < 3; i++) {
        CGRect btn = [self buttonRect:i];
        if (_hoveredBtn == i) {
            NSColor *hi = (i == 2) ? [NSColor colorWithSRGBRed:0.86 green:0.26 blue:0.26 alpha:0.32]
                                   : [NSColor colorWithWhite:1.0 alpha:0.16];
            [hi setFill];
            [[NSBezierPath bezierPathWithRoundedRect:btn xRadius:5 yRadius:5] fill];
        }
        NSColor *tint = NSColor.whiteColor;
        if (i == 2 && (_confirmDiscard || _hoveredBtn == 2))
            tint = [NSColor colorWithSRGBRed:1.0 green:0.48 blue:0.48 alpha:1.0];
        drawSymbolRec(icons[i], btn, 12.5, tint);
    }
}
@end

@implementation SNRecorder
- (void)showBar:(CGRect)frame {
    if (CGRectIsEmpty(frame))
        return;
    _bar = recordPanel(frame);
    SNRecordBarView *v = [[SNRecordBarView alloc] initWithFrame:NSMakeRect(0, 0, frame.size.width, frame.size.height)];
    v.recorder = self;
    v.english = _english;
    _bar.contentView = v;
    _barView = v;
    [_bar orderFrontRegardless];
}
- (void)showTip:(NSString *)text forButtonRect:(CGRect)btnRect {
    if (!text.length || !_bar || !_bar.isVisible)
        return;
    if (!_tipPanel) {
        _tipPanel = recordPanel(NSMakeRect(0, 0, 72, 22));
        _tipPanel.ignoresMouseEvents = YES;
        _tipPanel.level = NSScreenSaverWindowLevel + 1;
        _tipView = [[SNRecordTipView alloc] initWithFrame:NSMakeRect(0, 0, 72, 22)];
        _tipPanel.contentView = _tipView;
    }
    NSDictionary *attrs = @{
        NSFontAttributeName : [NSFont systemFontOfSize:11.0 weight:NSFontWeightMedium]
    };
    CGFloat pw = ceil([text sizeWithAttributes:attrs].width) + 16.0;
    CGFloat ph = 22.0;
    CGRect bf = _bar.frame;
    NSScreen *scr = _bar.screen ?: NSScreen.mainScreen ?: NSScreen.screens.firstObject;
    CGRect work = scr ? scr.visibleFrame : CGRectMake(0, 0, 1440, 900);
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
- (void)hideTip {
    [_tipPanel orderOut:nil];
}
- (void)barButtonPressed:(NSInteger)index {
    if (index == 2 && NSProcessInfo.processInfo.systemUptime >= _confirmUntil) {
        _confirmUntil = NSProcessInfo.processInfo.systemUptime + 3;
        _barView.confirmDiscard = YES;
        _barView.needsDisplay = YES;
        return;
    }
    [self hideTip];
    [self command:index == 0 ? @"toggle" : index == 2 ? @"recordCancel" : @"recordStop"];
}

static double now(void) {
    return CMTimeGetSeconds(CMClockGetTime(CMClockGetHostTimeClock()));
}
- (double)elapsed {
    return _thumb ? (_paused ? _pauseAt : now()) - _start - _offset : 0;
}
- (void)tick {
    if (_confirmUntil && NSProcessInfo.processInfo.systemUptime >= _confirmUntil) {
        _confirmUntil = 0;
        _barView.confirmDiscard = NO;
        _barView.needsDisplay = YES;
    }
    dispatch_async(_queue, ^{
        if (self->_ending)
            return;
        if (!self->_thumb && now() >= self->_deadline) {
            [self finish:NO error:@"recording_start_timeout"];
            return;
        }
        if (self->_writer.status == AVAssetWriterStatusFailed) {
            [self finish:NO error:self->_writer.error.localizedDescription ?: @"recording_writer_failed"];
            return;
        }
        double elapsed = self.elapsed;
        if (elapsed >= self->_limit || (!self->_gif && self->_thumb &&
            fileBytes(self->_movie) + 8 * 1024 * 1024 >= self->_maxBytes)) {
            [self finish:NO error:nil];
            return;
        }
        int seconds = MAX(0, (int)elapsed);
        BOOL paused = self->_paused;
        dispatch_async(dispatch_get_main_queue(), ^{
            self->_barView.paused = paused;
            self->_barView.timeText = [NSString stringWithFormat:@"%02d:%02d", seconds / 60, seconds % 60];
            self->_barView.needsDisplay = YES;
        });
    });
}
- (void)command:(NSString *)op {
    dispatch_async(_queue, ^{
        if (self->_ending)
            return;
        if ([op isEqual:@"recordStop"] || [op isEqual:@"recordCancel"]) {
            [self finish:[op isEqual:@"recordCancel"] || !_thumb error:nil];
            return;
        }
        BOOL pause = [op isEqual:@"toggle"] ? !self->_paused : [op isEqual:@"recordPause"];
        if (!self->_thumb || pause == self->_paused)
            return;
        self->_paused = pause;
        if (pause)
            self->_pauseAt = now();
        else
            self->_offset += now() - self->_pauseAt;
        SNEmit(self.session, @{@"kind":pause ? @"record.paused" : @"record.resumed"});
        dispatch_async(dispatch_get_main_queue(), ^{
            self->_barView.paused = pause;
            self->_barView.needsDisplay = YES;
            [self tick];
        });
    });
}
- (void)screenChanged:(NSNotification *)notification {
    (void)notification;
    [self command:@"recordStop"];
}
- (id)start:(NSDictionary *)args {
    CGRect rect = SNBounds(args[@"rect"]);
    NSString *identifier = SNValue(args[@"display_id"]);
    NSScreen *screen = nil;
    NSNumber *display = nil;
    for (NSScreen *candidate in NSScreen.screens) {
        NSNumber *key = candidate.deviceDescription[@"NSScreenNumber"];
        if ((!identifier || [identifier isEqual:key.stringValue]) &&
            CGRectContainsRect(SNFlip(candidate.frame), rect)) {
            screen = candidate;
            display = key;
            break;
        }
    }
    if (!screen || rect.size.width < 16 || rect.size.height < 16)
        return SNError(@"invalid_recording_area");
    _session = [args[@"session"] unsignedLongLongValue];
    _queue = dispatch_queue_create("sance.recording", DISPATCH_QUEUE_SERIAL);
    NSDictionary *prefs = args[@"prefs"];
    _gif = [prefs[@"format"] isEqual:@"gif"];
    _fps = [prefs[@"fps"] intValue];
    _limit = [args[@"seconds"] doubleValue];
    _maxBytes = [args[@"bytes"] unsignedLongLongValue];
    _path = [NSURL fileURLWithPath:args[@"path"]];
    _movie = _gif ? [_path URLByAppendingPathExtension:@"tmp.mp4"] : _path;
    if ([NSFileManager.defaultManager fileExistsAtPath:_path.path] ||
        [NSFileManager.defaultManager fileExistsAtPath:_movie.path])
        return SNError(@"recording_path_exists");
    _english = SNRecordingEnglish();
    CGRect area = SNFlip(rect);
    _border = recordPanel(CGRectInset(area, -2, -2));
    _border.contentView = [[SNRecordBorder alloc] initWithFrame:_border.contentView.bounds];
    _border.ignoresMouseEvents = YES;
    [_border orderFrontRegardless];
    [self showBar:barFrame(area, screen.visibleFrame)];
    NSArray *excluded = @[@(_border.windowNumber), @(_bar.windowNumber)];
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(screenChanged:)
        name:NSApplicationDidChangeScreenParametersNotification object:nil];
    _deadline = now() + 15;
    _timer = [NSTimer scheduledTimerWithTimeInterval:.2 repeats:YES block:^(NSTimer *timer) {
        (void)timer;
        [self tick];
    }];
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
        completionHandler:^(SCShareableContent *content, NSError *error) {
            dispatch_async(self->_queue, ^{
                if (self->_ending)
                    return;
                for (SCDisplay *target in content.displays) {
                    if (target.displayID == display.unsignedIntValue && CGRectContainsRect(target.frame, rect)) {
                        NSMutableArray *windows = [NSMutableArray array];
                        for (SCWindow *window in content.windows)
                            if ([excluded containsObject:@(window.windowID)])
                                [windows addObject:window];
                        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target
                                                                         excludingWindows:windows];
                        CGRect local = CGRectOffset(rect, -target.frame.origin.x, -target.frame.origin.y);
                        [self begin:filter rect:local args:args];
                        return;
                    }
                }
                [self finish:NO error:error.localizedDescription ?: @"display_configuration_changed"];
            });
        }];
    return @YES;
}
- (void)begin:(SCContentFilter *)filter rect:(CGRect)rect args:(NSDictionary *)args {
    CGFloat scale = MIN(filter.pointPixelScale, [args[@"side"] doubleValue] /
                        MAX(rect.size.width, rect.size.height));
    _width = MAX(2, 2 * (int)round(rect.size.width * scale / 2));
    _height = MAX(2, 2 * (int)round(rect.size.height * scale / 2));
    SCStreamConfiguration *config = [SCStreamConfiguration new];
    config.width = _width;
    config.height = _height;
    config.sourceRect = rect;
    config.showsCursor = [args[@"prefs"][@"show_cursor"] boolValue];
    config.minimumFrameInterval = CMTimeMake(1, _fps);
    config.queueDepth = 3;
    config.pixelFormat = kCVPixelFormatType_32BGRA;
    config.colorSpaceName = kCGColorSpaceSRGB;
    _stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:self];
    NSError *error = nil;
    _writer = [[AVAssetWriter alloc] initWithURL:_movie fileType:AVFileTypeMPEG4 error:&error];
    NSDictionary *settings = @{AVVideoCodecKey:AVVideoCodecTypeH264,
        AVVideoWidthKey:@(_width), AVVideoHeightKey:@(_height),
        AVVideoCompressionPropertiesKey:@{AVVideoExpectedSourceFrameRateKey:@(_fps),
            AVVideoAllowFrameReorderingKey:@NO, AVVideoMaxKeyFrameIntervalKey:@(_fps),
            AVVideoAverageBitRateKey:@(MIN(12000000, MAX(256000, _width * _height * _fps / 8)))}};
    _input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:settings];
    _input.expectsMediaDataInRealTime = YES;
    if (![_writer canAddInput:_input] ||
        ![_stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:_queue error:&error]) {
        [self finish:NO error:error.localizedDescription ?: @"recording_setup_failed"];
        return;
    }
    [_writer addInput:_input];
    if (![_writer startWriting]) {
        [self finish:NO error:_writer.error.localizedDescription ?: @"recording_writer_failed"];
        return;
    }
    [_writer startSessionAtSourceTime:kCMTimeZero];
    [_stream startCaptureWithCompletionHandler:^(NSError *failure) {
        if (failure)
            dispatch_async(self->_queue, ^{ [self finish:NO error:failure.localizedDescription]; });
    }];
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;
    dispatch_async(_queue, ^{
        [self finish:NO error:self->_thumb ? nil : error.localizedDescription];
    });
}
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample
        ofType:(SCStreamOutputType)type {
    if (_ending || _paused || stream != _stream || type != SCStreamOutputTypeScreen ||
        !CMSampleBufferDataIsReady(sample) || !CMSampleBufferGetImageBuffer(sample))
        return;
    NSArray *info = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
    NSNumber *status = info.firstObject[SCStreamFrameInfoStatus];
    if (!status || status.integerValue != SCFrameStatusComplete)
        return;
    if (_writer.status == AVAssetWriterStatusFailed) {
        [self finish:NO error:_writer.error.localizedDescription ?: @"recording_writer_failed"];
        return;
    }
    if (!_input.readyForMoreMediaData)
        return;
    double pts = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sample));
    if (!isfinite(pts))
        return;
    BOOL first = !_thumb;
    if (first)
        _start = pts;
    double time = pts - _start - _offset;
    if (!first && time <= _last)
        return;
    if (time >= _limit) {
        [self finish:NO error:nil];
        return;
    }
    CMSampleTimingInfo timing = {CMTimeMake(1, _fps), CMTimeMakeWithSeconds(time, 60000), kCMTimeInvalid};
    CMSampleBufferRef retimed = NULL;
    OSStatus result = CMSampleBufferCreateCopyWithNewTiming(NULL, sample, 1, &timing, &retimed);
    BOOL ok = result == noErr && [_input appendSampleBuffer:retimed];
    if (retimed) CFRelease(retimed);
    if (!ok) {
        [self finish:NO error:_writer.error.localizedDescription ?: @"recording_encode_failed"];
        return;
    }
    _last = time;
    if (first) {
        _thumb = thumbnail(CMSampleBufferGetImageBuffer(sample));
        if (!_thumb)
            [self finish:NO error:@"recording_thumbnail_failed"];
        else
            SNEmit(_session, @{@"kind":@"record.started"});
    }
}

- (void)complete:(double)duration cancelled:(BOOL)cancel error:(NSString *)error {
    if (_gif)
        [NSFileManager.defaultManager removeItemAtURL:_movie error:nil];
    if (!cancel && !error && (!fileBytes(_path) || fileBytes(_path) > _maxBytes))
        error = @"recording_limit";
    NSDictionary *event;
    if (cancel || error) {
        [NSFileManager.defaultManager removeItemAtURL:_path error:nil];
        event = cancel ? @{@"kind":@"record.cancelled"} : @{@"kind":@"record.failed", @"message":error};
    } else {
        event = @{@"kind":@"record.completed", @"width":@(_width), @"height":@(_height),
                  @"duration_ms":@(llround(duration * 1000)), @"thumb":[_thumb base64EncodedStringWithOptions:0]};
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        activeRecording = nil;
        SNEmit(self.session, event);
    });
}
- (void)exportGIF:(double)duration {
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:_movie options:nil];
    [asset loadTracksWithMediaType:AVMediaTypeVideo completionHandler:^(NSArray<AVAssetTrack *> *tracks,
                                                                       NSError *error) {
        dispatch_async(self->_queue, ^{
            int count = MAX(1, (int)round(duration * self->_fps));
            while (tracks.count && count > 0) {
                @autoreleasepool {
                    if (!writeGIF(asset, tracks.firstObject, self->_path, count, self->_fps, 0, NULL, NULL))
                        break;
                    uint64_t bytes = fileBytes(self->_path);
                    if (bytes <= self->_maxBytes) {
                        [self complete:(double)count / self->_fps cancelled:NO error:nil];
                        return;
                    }
                    // ImageIO requires a frame count up front. Retry a shorter
                    // prefix instead of truncating an already encoded file.
                    [NSFileManager.defaultManager removeItemAtURL:self->_path error:nil];
                    count = (int)(count * self->_maxBytes * .98 / bytes);
                }
            }
            [self complete:0 cancelled:NO error:error.localizedDescription ?: @"gif_export_failed"];
        });
    }];
}
- (void)finish:(BOOL)cancel error:(NSString *)error {
    if (_ending)
        return;
    _ending = YES;
    double duration = MIN(_limit, MAX(self.elapsed, _last + 1.0 / _fps));
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSNotificationCenter.defaultCenter removeObserver:self];
        [self->_timer invalidate];
        self->_timer = nil;
        [self->_tipPanel orderOut:nil];
        [self->_border orderOut:nil];
        [self->_bar orderOut:nil];
        self->_tipPanel = self->_border = self->_bar = nil;
        self->_barView = nil;
        self->_tipView = nil;
    });
    [_stream removeStreamOutput:self type:SCStreamOutputTypeScreen error:nil];
    [_stream stopCaptureWithCompletionHandler:nil];
    _stream = nil;
    if (cancel || error || !_thumb || _writer.status != AVAssetWriterStatusWriting) {
        if (_writer.status == AVAssetWriterStatusWriting)
            [_writer cancelWriting];
        [self complete:0 cancelled:cancel error:error ?: _writer.error.localizedDescription ?: @"recording_empty"];
        return;
    }
    [_writer endSessionAtSourceTime:CMTimeMakeWithSeconds(duration, 60000)];
    [_input markAsFinished];
    [_writer finishWritingWithCompletionHandler:^{
        dispatch_async(self->_queue, ^{
            if (self->_writer.status != AVAssetWriterStatusCompleted)
                [self complete:0 cancelled:NO error:self->_writer.error.localizedDescription ?: @"recording_writer_failed"];
            else if (self->_gif)
                [self exportGIF:duration];
            else
                [self complete:duration cancelled:NO error:nil];
        });
    }];
}
@end

id SNConvertMp4ToGif(NSDictionary *args) {
    NSString *srcPath = SNValue(args[@"src"]);
    NSString *dstPath = SNValue(args[@"dst"]);
    if (!srcPath.length || !dstPath.length)
        return SNError(@"invalid_gif_paths");
    NSURL *srcUrl = [NSURL fileURLWithPath:srcPath];
    NSURL *dstUrl = [NSURL fileURLWithPath:dstPath];
    int fps = MAX(1, [args[@"fps"] intValue] ?: 15);
    double maxSecs = MAX(1.0, [args[@"seconds"] doubleValue] ?: 15.0);
    CGFloat maxSide = MAX(64.0, [args[@"side"] doubleValue] ?: 960.0);
    uint64_t maxBytes = [args[@"bytes"] unsignedLongLongValue] ?: (32ULL * 1024 * 1024);

    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:srcUrl options:nil];
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    NSObject *gate = [NSObject new];
    __block BOOL completed = NO;
    __block AVAssetTrack *track = nil;
    __block double totalSecs = 0;
    [asset loadTracksWithMediaType:AVMediaTypeVideo completionHandler:^(NSArray<AVAssetTrack *> *tracks,
                                                                       NSError *err) {
        (void)err;
        @synchronized (gate) {
            if (completed) return;
            track = tracks.firstObject;
        }
        if (track) {
            [asset loadValuesAsynchronouslyForKeys:@[@"duration"] completionHandler:^{
                @synchronized (gate) {
                    if (completed) return;
                    AVKeyValueStatus status = [asset statusOfValueForKey:@"duration" error:nil];
                    if (status == AVKeyValueStatusLoaded)
                        totalSecs = CMTimeGetSeconds(asset.duration);
                    completed = YES;
                }
                dispatch_semaphore_signal(sem);
            }];
        } else {
            @synchronized (gate) { completed = YES; }
            dispatch_semaphore_signal(sem);
        }
    }];
    BOOL ready = dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC)) == 0;
    if (!ready) {
        @synchronized (gate) { completed = YES; }
        return SNError(@"gif_source_timeout");
    }
    if (!track || !isfinite(totalSecs) || totalSecs <= 0)
        return SNError(@"gif_source_invalid");

    double clipped = MIN(totalSecs, maxSecs);
    int count = MAX(1, (int)round(clipped * fps));
    CGSize outSize = CGSizeZero;
    NSData *thumb = nil;
    NSDictionary *result = nil;
    while (count > 0) {
        @autoreleasepool {
            [NSFileManager.defaultManager removeItemAtURL:dstUrl error:nil];
            if (!writeGIF(asset, track, dstUrl, count, fps, maxSide, &outSize, &thumb))
                break;
            uint64_t bytes = fileBytes(dstUrl);
            if (bytes > 0 && bytes <= maxBytes && thumb.length && outSize.width >= 2 && outSize.height >= 2) {
                NSString *b64 = [thumb base64EncodedStringWithOptions:0];
                if (b64.length) {
                    result = @{
                        @"width" : @((int)outSize.width),
                        @"height" : @((int)outSize.height),
                        @"duration_ms" : @(llround(((double)count / fps) * 1000.0)),
                        @"thumb" : b64
                    };
                    break;
                }
            }
            [NSFileManager.defaultManager removeItemAtURL:dstUrl error:nil];
            if (!bytes)
                break;
            int next = (int)(count * maxBytes * 0.94 / bytes);
            if (next >= count)
                next = count - 1;
            count = next;
        }
    }
    return result ?: SNError(@"gif_convert_failed");
}

static NSPanel *noticePanel;
static SNRecordTipView *noticeView;
static uint64_t noticeToken;

void SNShowRecordNotice(NSString *text) {
    if (!text.length)
        return;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!noticePanel) {
            noticePanel = recordPanel(NSMakeRect(0, 0, 180, 32));
            noticePanel.ignoresMouseEvents = YES;
            noticePanel.level = NSScreenSaverWindowLevel + 1;
            noticeView = [[SNRecordTipView alloc] initWithFrame:NSMakeRect(0, 0, 180, 32)];
            noticePanel.contentView = noticeView;
        }
        NSDictionary *attrs = @{
            NSFontAttributeName : [NSFont systemFontOfSize:11.0 weight:NSFontWeightMedium]
        };
        CGFloat pw = ceil([text sizeWithAttributes:attrs].width) + 24.0;
        CGFloat ph = 30.0;
        NSScreen *scr = NSScreen.mainScreen ?: NSScreen.screens.firstObject;
        CGRect work = scr ? scr.visibleFrame : CGRectMake(0, 0, 1440, 900);
        CGFloat x = round(NSMidX(work) - pw / 2.0);
        CGFloat y = round(NSMinY(work) + 28.0);
        noticeView.text = text;
        [noticePanel setFrame:NSMakeRect(x, y, pw, ph) display:NO];
        noticeView.needsDisplay = YES;
        [noticePanel orderFrontRegardless];
        uint64_t tok = ++noticeToken;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(1.8 * NSEC_PER_SEC)),
                       dispatch_get_main_queue(), ^{
            if (noticeToken == tok)
                [noticePanel orderOut:nil];
        });
    });
}

id SNRecording(NSDictionary *args) {
    NSString *op = args[@"op"];
    if ([op isEqual:@"recordStart"]) {
        if (activeRecording)
            return SNError(@"recording_busy");
        SNRecorder *recorder = [SNRecorder new];
        id result = [recorder start:args];
        if ([result isEqual:@YES])
            activeRecording = recorder;
        return result;
    }
    if (!activeRecording || activeRecording.session != [args[@"session"] unsignedLongLongValue])
        return SNError(@"recording_inactive");
    [activeRecording command:op];
    return @YES;
}
